#!/usr/bin/env -S uv run
# /// script
# requires-python = ">=3.12"
# dependencies = [
#     "hebrew==0.8.1",
#     "httpx==0.28.1",
#     "jiwer==4.0.0",
#     "numpy==2.4.1",
#     "opencc-python-reimplemented==0.1.7",
#     "whisper-normalizer==1.1.1",
# ]
# ///

"""
Measure how accurate each catalog model is in each language, with Vibe's own engine and the exact
files the catalog ships, and write the result into website/public/models.json.

  uv run scripts/model_accuracy.py plan                      # what a full run downloads and needs
  uv run scripts/model_accuracy.py run                       # the full run; stops and resumes safely
  uv run scripts/model_accuracy.py run --languages he,en --max-mb 90   # a sample
  uv run scripts/model_accuracy.py report                    # rates, intervals, paired differences
  uv run scripts/model_accuracy.py publish                   # write models.json

models.json is live for every installed version the moment it is merged: read `report` first.

Test set: FLEURS test split (google/fleurs, CC BY 4.0), clean read sentences. It says which model
makes fewer mistakes, not how many mistakes a noisy meeting will have.

Scoring: word error rate (character error rate for Chinese, Japanese and Korean) with jiwer, after
OpenAI's Whisper normalizers. Hebrew follows github.com/ivrit-ai/hebrew-asr-bench: niqqud, bidi marks
and quotes are removed first, and only the recordings that project's listeners approved are scored.
Turkish, Arabic, Hindi and Thai are left out: the Whisper normalizer breaks their words apart.

Intervals: 95% bootstrap over sentences, not recordings, since several people read the same sentence.
"""

import argparse
import csv
import hashlib
import io
import json
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import time
from functools import cache
from itertools import pairwise
from pathlib import Path

import httpx
import jiwer
import numpy as np

ROOT = Path(__file__).resolve().parent.parent
CATALOG = ROOT / "website/public/models.json"
DATASET = "https://huggingface.co/datasets/google/fleurs/resolve/70bb2e84b976b7e960aa89f1c648e09c59f894dd/data"
HEBREW_REVIEW = "https://raw.githubusercontent.com/ivrit-ai/hebrew-asr-bench/0339c0725219066ae304cdf0cf9b4ab273da3482/scripts/clean_clips.tsv"

LANGUAGES = {
    "bg": "bg_bg", "cs": "cs_cz", "da": "da_dk", "de": "de_de", "el": "el_gr", "en": "en_us", "es": "es_419",
    "et": "et_ee", "fi": "fi_fi", "fr": "fr_fr", "he": "he_il", "hr": "hr_hr", "hu": "hu_hu", "it": "it_it",
    "ja": "ja_jp", "ko": "ko_kr", "lt": "lt_lt", "lv": "lv_lv", "mt": "mt_mt", "nl": "nl_nl", "no": "nb_no",
    "pl": "pl_pl", "pt": "pt_br", "ro": "ro_ro", "ru": "ru_ru", "sk": "sk_sk", "sl": "sl_si", "sv": "sv_se",
    "uk": "uk_ua", "vi": "vi_vn", "zh": "cmn_hans_cn",
}  # fmt: skip
CHARACTER_LANGUAGES = {"ja", "ko", "zh"}

# Their makers list FLEURS as training data, so a score here would flatter them. Measured when asked
# for by name, never published.
TRAINED_ON_FLEURS = {
    "nemotron-3.5-asr-streaming-0.6b": "https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b",
    "orukeet-0.6b": "https://github.com/Oruk-AI/orukeet/blob/main/training/README.md",
    "zipformer2-66m-streaming-sk": "https://huggingface.co/neurlang/zipformer2-66m-streaming-sk",
}

# What a number needs before it is published.
MIN_RECORDINGS = 150
MIN_SENTENCES = 100
MAX_HALF_WIDTH = 2.0  # percentage points

# The app's defaults (desktop/src/providers/preference.tsx).
OPTIONS = {"sampling_strategy": "beam_search", "beam_size": "5", "best_of": "5", "n_threads": "4"}


def app_data() -> Path:
    name = "github.com.thewh1teagle.vibe"
    if sys.platform == "darwin":
        return Path.home() / "Library/Application Support" / name
    if sys.platform == "win32":
        return Path(os.environ["LOCALAPPDATA"]) / name
    return Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local/share")) / name


def default_engine() -> Path:
    """The released engine `chore setup` fetched, which is the one the app ships."""
    system = {"darwin": "apple-darwin", "win32": "pc-windows-msvc.exe"}.get(sys.platform, "unknown-linux-gnu")
    machine = "aarch64" if platform.machine() in ("arm64", "aarch64") else "x86_64"
    return ROOT / f"desktop/src-tauri/binaries/vibe-server-{machine}-{system}"


def sha256(path: Path) -> str:
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


# ---- scoring


@cache
def normalizer(language: str):
    from whisper_normalizer.basic import BasicTextNormalizer
    from whisper_normalizer.english import EnglishTextNormalizer

    if language == "en":
        return EnglishTextNormalizer()
    basic = BasicTextNormalizer(split_letters=language in CHARACTER_LANGUAGES)
    if language == "he":
        from hebrew import Hebrew

        drop = dict.fromkeys(map(ord, "\u061c\u200b\u200c\u200d\u200e\u200f\u202a\u202b\u202c\u202d\u202e\u2066\u2067\u2068\u2069\ufeff\"'״“”„‟«»＂"))
        return lambda text: basic(Hebrew(text).no_niqqud().string.translate(drop))
    if language == "zh":
        from opencc import OpenCC

        simplified = OpenCC("t2s")
        return lambda text: basic(simplified.convert(text))
    return basic


def score(language: str, reference: str, text: str) -> tuple[int, int]:
    """(errors, reference length) in words, or characters where words are not written apart."""
    clean = normalizer(language)
    wanted, got = clean(reference).split(), clean(text).split()
    if not wanted:
        return 0, 0
    result = jiwer.process_words(" ".join(wanted), " ".join(got))
    return result.substitutions + result.deletions + result.insertions, len(wanted)


def resamples(sentences: list[str]) -> np.ndarray:
    """How often each sentence is drawn in each bootstrap round; the same for every model, so paired."""
    count = len(set(sentences))
    return np.random.default_rng(0).multinomial(count, np.full(count, 1 / count), size=10_000)


def per_sentence(rows: list[dict]) -> tuple[np.ndarray, np.ndarray]:
    ids = {sentence: i for i, sentence in enumerate(sorted({row["sentence"] for row in rows}))}
    errors, lengths = np.zeros(len(ids)), np.zeros(len(ids))
    for row in rows:
        errors[ids[row["sentence"]]] += row["errors"]
        lengths[ids[row["sentence"]]] += row["length"]
    return errors, lengths


def rate(rows: list[dict]) -> tuple[float, float, float, np.ndarray]:
    errors, lengths = per_sentence(rows)
    draws = resamples([row["sentence"] for row in rows])
    boot = 100 * (draws @ errors) / (draws @ lengths)
    low, high = np.percentile(boot, [2.5, 97.5])
    return 100 * errors.sum() / lengths.sum(), float(low), float(high), boot


# ---- data


@cache
def hebrew_approved() -> set[str]:
    lines = httpx.get(HEBREW_REVIEW, follow_redirects=True).raise_for_status().text.splitlines()
    rows = csv.DictReader(lines, delimiter="\t")
    return {row["file"] for row in rows if row["dataset"] == "fleurs" and row["decision"] == "keep"}


def references(language: str) -> dict[str, dict]:
    url = f"{DATASET}/{LANGUAGES[language]}/test.tsv"
    text = httpx.get(url, follow_redirects=True, timeout=60).raise_for_status().text
    clips = {}
    # Not csv.reader: some sentences hold a lone quote mark.
    for line in text.strip().split("\n"):
        sentence, file, _raw, transcription, _letters, samples, _gender = line.split("\t")
        clips[file] = {"sentence": sentence, "reference": transcription, "seconds": int(samples) / 16000}
    return clips


class Counted(io.RawIOBase):
    """The download as a file for tarfile, counting bytes so a sample can stop early."""

    def __init__(self, chunks):
        self.chunks, self.buffer, self.total = chunks, b"", 0

    def readable(self):
        return True

    def readinto(self, target):
        if not self.buffer:
            self.buffer = next(self.chunks, b"")
            self.total += len(self.buffer)
        size = min(len(target), len(self.buffer))
        target[:size], self.buffer = self.buffer[:size], self.buffer[size:]
        return size


def fetch_audio(language: str, folder: Path, max_mb: float | None) -> list[str]:
    """The test recordings in archive order (their names are random), all of them or the first `max_mb`."""
    marker = folder / "complete.json"
    if marker.exists():
        return json.loads(marker.read_text())
    folder.mkdir(parents=True, exist_ok=True)
    known, files = references(language), []
    url = f"{DATASET}/{LANGUAGES[language]}/audio/test.tar.gz"
    with httpx.stream("GET", url, follow_redirects=True, timeout=60) as response:
        response.raise_for_status()
        source = Counted(response.iter_bytes(1 << 18))
        with tarfile.open(fileobj=io.BufferedReader(source), mode="r|gz") as archive:
            for member in archive:
                name = Path(member.name).name
                if not member.isfile() or name not in known:
                    continue
                (folder / name).write_bytes(archive.extractfile(member).read())
                files.append(name)
                if max_mb and source.total > max_mb * 1e6:
                    break
    marker.write_text(json.dumps(files))
    print(f"{language}: {len(files)} of {len(known)} recordings, {source.total / 1e6:.0f} MB downloaded")
    return files


# ---- models and engine


def find_models(catalog: dict, folders: list[Path]) -> dict[str, Path]:
    """Catalog id to the local file with the very bytes the catalog ships, whatever it is called."""
    files = [path for folder in folders if folder.is_dir() for path in folder.iterdir() if path.suffix in (".bin", ".gguf")]
    found = {}
    for model in catalog["models"]:
        for path in files:
            if path.stat().st_size == model["size"] and sha256(path) == model["sha256"]:
                found[model["id"]] = path
                break
    return found


def download_model(model: dict, folder: Path) -> Path:
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / f"{model['id']}{Path(httpx.URL(model['url']).path).suffix}"
    print(f"downloading {model['id']}, {model['size'] / 1e9:.1f} GB")
    with httpx.stream("GET", model["url"], follow_redirects=True, timeout=60) as response, path.open("wb") as file:
        response.raise_for_status()
        for chunk in response.iter_bytes(1 << 20):
            file.write(chunk)
    if sha256(path) != model["sha256"]:
        path.unlink()
        sys.exit(f"{model['id']}: the download does not match the catalog's sha256")
    return path


class Engine:
    def __init__(self, binary: Path, vad: Path):
        if not binary.exists():
            sys.exit(f"no engine at {binary}; run `chore setup` or pass --engine")
        self.version = subprocess.run([binary, "--version"], capture_output=True, text=True, check=True).stdout.split()[-1].lstrip("v")
        self.vad = vad
        env = {**os.environ, "VIBE_SERVER_ALLOW_LOCAL_PATH": "1"}
        self.process = subprocess.Popen([binary, "serve", "--port", "0"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, env=env)
        port = json.loads(self.process.stdout.readline())["port"]
        self.http = httpx.Client(base_url=f"http://127.0.0.1:{port}", timeout=600)

    def language_of(self, path: Path, language: str) -> str | None:
        """The model's own code for a language (`en-US` for `en`), or None when it cannot be asked for it."""
        response = self.http.post("/v1/models/metadata", json={"path": str(path)}).raise_for_status()
        offered = response.json()["capabilities"]["languages"]
        if not offered or language in offered:
            return language
        names = {language, "nb"} if language == "no" else {language}
        return next((code for code in offered if code.split("-")[0].lower() in names), None)

    def load(self, path: Path):
        self.http.post("/v1/models/load", json={"path": str(path)}).raise_for_status()

    def transcribe(self, audio: Path, language: str) -> str | None:
        """The text, or None when the engine refused the recording twice."""
        form = {**OPTIONS, "path": str(audio), "language": language, "vad_model": str(self.vad)}
        for _ in range(2):
            response = self.http.post("/v1/audio/transcriptions", files={key: (None, value) for key, value in form.items()})
            if response.is_success:
                return response.json()["text"]
        print(f"{audio.name}: {response.text.strip()}")
        return None

    def close(self):
        self.process.terminate()
        self.process.wait()


# ---- commands


def speaks(model: dict, language: str) -> bool:
    return "*" in model["languages"] or language in model["languages"]


def wanted(args, catalog: dict) -> tuple[list[str], list[dict]]:
    languages = args.languages.split(",") if args.languages else list(LANGUAGES)
    if unknown := set(languages) - set(LANGUAGES):
        sys.exit(f"no test for: {', '.join(sorted(unknown))}")
    names = args.models.split(",") if args.models else [m["id"] for m in catalog["models"] if m["id"] not in TRAINED_ON_FLEURS]
    models = [m for m in catalog["models"] if m["id"] in names]
    if missing := set(names) - {m["id"] for m in models}:
        sys.exit(f"not in the catalog: {', '.join(sorted(missing))}")
    return languages, [m for m in models if any(speaks(m, language) for language in languages)]


def plan(args, catalog):
    languages, models = wanted(args, catalog)
    found = find_models(catalog, [args.models_dir, args.work / "models"])
    audio, seconds = {}, {m["id"]: 0.0 for m in models}
    for language in languages:
        head = httpx.head(f"{DATASET}/{LANGUAGES[language]}/audio/test.tar.gz", follow_redirects=True, timeout=60)
        audio[language] = int(head.headers["content-length"])
        length = sum(clip["seconds"] for clip in references(language).values())
        for model in models:
            if speaks(model, language):
                seconds[model["id"]] += length
    missing = [m for m in models if m["id"] not in found]
    for model in models:
        print(f"{model['id']:34} {seconds[model['id']] / 3600:6.1f} h of audio  {'here' if model['id'] in found else 'to download'}")
    print(f"models to download: {sum(m['size'] for m in missing) / 1e9:.1f} GB, kept until you delete {args.work / 'models'}")
    print(f"recordings to download: {sum(audio.values()) / 1e9:.1f} GB; one language at a time, at most about {2.2 * max(audio.values()) / 1e9:.1f} GB on disk")


def run(args, catalog):
    languages, models = wanted(args, catalog)
    paths = find_models(catalog, [args.models_dir, args.work / "models"])
    for model in models:
        if model["id"] not in paths and args.download_models:
            paths[model["id"]] = download_model(model, args.work / "models")
        elif model["id"] not in paths:
            print(f"skipping {model['id']}: not on this computer (--download-models fetches it)")
    helper = next(entry for entry in catalog["helperModels"] if entry["id"] == "vad")
    vad = args.models_dir / helper["filename"]
    if not vad.exists() or sha256(vad) != helper["sha256"]:
        sys.exit(f"the catalog's VAD file is not in {args.models_dir}; open Vibe once or transcribe with a Parakeet model")

    engine = Engine(args.engine, vad)
    try:
        for language in languages:
            audio = args.work / "audio" / language
            files = fetch_audio(language, audio, args.max_mb)
            known = references(language)
            for model in models:
                if model["id"] in paths and speaks(model, language):
                    transcribe_all(engine, model, paths[model["id"]], language, audio, files, known, args.work)
            if not args.keep_audio:
                shutil.rmtree(audio)
    finally:
        engine.close()
    report(args, catalog)


def transcribe_all(engine, model, path, language, audio, files, known, work):
    """One JSON line per recording, so an interrupted run continues where it stopped."""
    output = work / "results" / language / f"{model['id']}.jsonl"
    output.parent.mkdir(parents=True, exist_ok=True)
    stamp = {"sha256": model["sha256"], "engine": engine.version}
    rows = [json.loads(line) for line in output.read_text().splitlines()] if output.exists() else []
    rows = [row for row in rows if {key: row[key] for key in stamp} == stamp]
    output.write_text("".join(json.dumps(row, ensure_ascii=False) + "\n" for row in rows))
    done = {row["file"] for row in rows}
    todo = [name for name in files if name not in done]
    if not todo:
        return
    code = engine.language_of(path, language)
    if code is None:
        print(f"{language} {model['id']}: skipped, the file does not offer this language")
        return
    engine.load(path)
    engine.transcribe(audio / todo[0], code)  # warm-up, so the timing is fair
    started = time.monotonic()
    with output.open("a") as file:
        for name in todo:
            before = time.monotonic()
            text = engine.transcribe(audio / name, code)
            # A refused recording counts as an empty text: every word of it is an error.
            row = {"file": name, **known[name], "text": text or "", "failed": text is None, "took": round(time.monotonic() - before, 3), **stamp}
            file.write(json.dumps(row, ensure_ascii=False) + "\n")
            file.flush()
    print(f"{language} {model['id']}: {len(todo)} recordings in {(time.monotonic() - started) / 60:.1f} min", flush=True)


def scored(work: Path, language: str, model_id: str) -> list[dict]:
    path = work / "results" / language / f"{model_id}.jsonl"
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    if language == "he":
        rows = [row for row in rows if row["file"] in hebrew_approved()]
    for row in rows:
        row["errors"], row["length"] = score(language, row["reference"], row["text"])
    return [row for row in rows if row["length"]]


def results(args, catalog) -> dict[str, dict[str, list[dict]]]:
    """Language to model to scored rows, only for the file the catalog ships today."""
    found = {}
    for language in LANGUAGES:
        for model in catalog["models"]:
            if (args.work / "results" / language / f"{model['id']}.jsonl").exists():
                rows = [row for row in scored(args.work, language, model["id"]) if row["sha256"] == model["sha256"]]
                if rows:
                    found.setdefault(language, {})[model["id"]] = rows
    return found


def shortfall(model_id: str, rows: list[dict], low: float, high: float) -> str | None:
    """Why a number may not be published, or None."""
    if model_id in TRAINED_ON_FLEURS:
        return "trained on FLEURS"
    if failed := sum(row.get("failed", False) for row in rows):
        return f"the engine refused {failed} recordings"
    if len(rows) < MIN_RECORDINGS or len({row["sentence"] for row in rows}) < MIN_SENTENCES:
        return "too few recordings"
    if (high - low) / 2 > MAX_HALF_WIDTH:
        return "interval too wide"
    return None


def report(args, catalog):
    for language, models in results(args, catalog).items():
        unit = "characters" if language in CHARACTER_LANGUAGES else "words"
        print(f"\n{language}: errors per 100 {unit}, 95% interval")
        boots = {}
        for model_id, rows in models.items():
            value, low, high, boot = rate(rows)
            boots[model_id] = (value, boot, {row["file"] for row in rows})
            speed = sum(row["seconds"] for row in rows) / sum(row["took"] for row in rows)
            note = shortfall(model_id, rows, low, high)
            sentences = len({row["sentence"] for row in rows})
            size = f"{len(rows)} recordings, {sentences} sentences, {sum(row['length'] for row in rows)} {unit}"
            print(f"  {model_id:34} {value:5.1f}  [{low:.1f}, {high:.1f}]  {size}, {speed:.0f}x real time{f'  NOT PUBLISHED: {note}' if note else ''}")
        ordered = sorted(boots, key=lambda model_id: boots[model_id][0])
        for better, worse in pairwise(ordered):
            if boots[better][2] != boots[worse][2]:
                print(f"  {better} and {worse} were not run on the same recordings")
                continue
            difference = boots[worse][1] - boots[better][1]
            low, high = np.percentile(difference, [2.5, 97.5])
            verdict = "a real difference" if low > 0 else "no clear difference"
            print(f"  {worse} - {better}: {boots[worse][0] - boots[better][0]:+.1f} [{low:+.1f}, {high:+.1f}], {verdict}")


def publish(args, catalog):
    for model in catalog["models"]:
        entries = {}
        for language, models in results(args, catalog).items():
            rows = models.get(model["id"])
            if not rows:
                continue
            value, low, high, _ = rate(rows)
            if note := shortfall(model["id"], rows, low, high):
                print(f"{language} {model['id']}: not published, {note}")
                continue
            entries[language] = {
                "metric": "cer" if language in CHARACTER_LANGUAGES else "wer",
                "errors": round(value, 1),
                "low": round(low, 1),
                "high": round(high, 1),
                "recordings": len(rows),
                "engine": rows[0]["engine"],
            }
        if entries:
            # Numbers of a different file are dropped; those of other languages stay.
            kept = model.get("accuracy", {})
            kept = kept.get("languages", {}) if kept.get("sha256") == model["sha256"] else {}
            model["accuracy"] = {"test": "fleurs", "sha256": model["sha256"], "languages": dict(sorted({**kept, **entries}.items()))}
            print(f"{model['id']}: {', '.join(entries)}")
    CATALOG.write_text(json.dumps(catalog, ensure_ascii=False, indent="\t") + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=["plan", "run", "report", "publish"])
    parser.add_argument("--languages", help="comma separated, default all")
    parser.add_argument("--models", help="catalog ids, comma separated; default all not trained on the test set")
    parser.add_argument("--max-mb", type=float, help="stop each language's download here: a sample, not the full test")
    parser.add_argument("--download-models", action="store_true", help="fetch catalog models that are not on this computer")
    parser.add_argument("--keep-audio", action="store_true")
    parser.add_argument("--engine", type=Path, default=default_engine())
    parser.add_argument("--models-dir", type=Path, default=app_data())
    parser.add_argument("--work", type=Path, default=ROOT / "plans/model-accuracy", help="downloads and results")
    args = parser.parse_args()
    catalog = json.loads(CATALOG.read_text())
    {"plan": plan, "run": run, "report": report, "publish": publish}[args.command](args, catalog)


if __name__ == "__main__":
    main()
