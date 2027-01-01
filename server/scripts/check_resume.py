# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Does a transcription that was stopped and continued equal one that was not?

Transcribes a recording whole, then stops it at many points (inside words, in pauses, right at the
start, near the end), continues each from its last checkpoint, and compares words, times and
speakers with the whole run. Also measured, for scale: two whole runs against each other, and the
obvious alternative of cutting the audio at the stop and joining the two transcripts.

    uv run server/scripts/check_resume.py --server server/target/release/vibe-server \\
        --vad ggml-silero-v6.2.0.bin --model parakeet.gguf --audio talk.wav --language en

"Identical" is every segment, word, time and speaker, exactly. Whisper's `no_speech_prob`
is reported apart, and must stay within the difference between two whole runs.

The recording is a 16 kHz mono s16 WAV. Exits 1 when a continued transcript is not identical.
"""

import argparse
import difflib
import json
import os
import random
import signal
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
import uuid
import wave
from pathlib import Path

# Two whole runs differ by up to about 4e-5: the first window of a new process reads zeros.
JITTER = 1e-4


class Server:
    def __init__(self, binary, model, no_gpu):
        env = {**os.environ, "VIBE_SERVER_ALLOW_LOCAL_PATH": "1"}
        self.process = subprocess.Popen(
            [binary, "serve", "--port", "0"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env
        )
        self.base = f"http://127.0.0.1:{json.loads(self.process.stdout.readline())['port']}"
        body = {"path": model, **({"no_gpu": True} if no_gpu else {})}
        headers = {"Content-Type": "application/json"}
        urllib.request.urlopen(
            urllib.request.Request(f"{self.base}/v1/models/load", json.dumps(body).encode(), headers), timeout=600
        ).read()

    def events(self, fields):
        boundary = uuid.uuid4().hex
        form = "".join(
            f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"\r\n\r\n{value}\r\n' for name, value in fields.items()
        )
        request = urllib.request.Request(
            f"{self.base}/v1/audio/transcriptions",
            f"{form}--{boundary}--\r\n".encode(),
            {"Content-Type": f"multipart/form-data; boundary={boundary}"},
        )
        with urllib.request.urlopen(request, timeout=3600) as response:
            for line in response:
                yield json.loads(line)

    def stop(self, sign=signal.SIGTERM):
        self.process.send_signal(sign)
        self.process.wait()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.process.poll() is None:
            self.stop()


class Run:
    """The segments of a request, and each checkpoint with how many segments came before it."""

    def __init__(self, events):
        self.segments, self.checkpoints, self.resumed = [], [], None
        self.error, self.complete = None, False
        self.progress = []
        try:
            for event in events:
                kind = event.pop("type")
                if kind == "segment":
                    self.segments.append(event)
                elif kind == "checkpoint":
                    self.checkpoints.append((event["time"], event["state"], len(self.segments)))
                elif kind == "resumed":
                    self.resumed = event["time"]
                elif kind == "progress":
                    self.progress.append(event["progress"])
                elif kind == "error":
                    self.error = event
                elif kind == "result":
                    self.complete = True
        except (OSError, ValueError, EOFError) as error:
            self.error = {"code": "connection", "message": str(error)}


def words(segments):
    """(text, start, end, speaker) of every word; a segment without word times gives its own."""
    out = []
    for segment in segments:
        speaker = segment.get("speaker")
        timed = segment.get("words") or [{"text": w, "start": segment["start"], "end": segment["end"]} for w in segment["text"].split()]
        out += [(word["text"].strip(), word["start"], word["end"], speaker) for word in timed if word["text"].strip()]
    return out


def leaves(item, path=""):
    if isinstance(item, dict):
        for name, value in sorted(item.items()):
            yield from leaves(value, f"{path}.{name}")
    elif isinstance(item, list):
        for value in item:
            yield from leaves(value, path)
    else:
        yield path, item


def other_numbers(whole, other):
    """The largest difference in a fraction that is not a time (`no_speech_prob`), or None when
    anything else differs: a field, a text, a time, a speaker, the number of segments or words."""
    a, b, worst = list(leaves(whole)), list(leaves(other)), 0.0
    if len(a) != len(b):
        return None
    for (left, x), (right, y) in zip(a, b):
        if left == right and x == y:
            continue
        if left != right or not (isinstance(x, float) and isinstance(y, float)) or left.endswith((".start", ".end")):
            return None
        worst = max(worst, abs(x - y))
    return worst


def compare(whole, other):
    """Words changed (Levenshtein-like, from the matching blocks), largest time shift, speaker changes."""
    a, b = words(whole), words(other)
    matcher = difflib.SequenceMatcher(None, [w[0] for w in a], [w[0] for w in b], autojunk=False)
    changed, shift, speakers = 0, 0.0, 0
    for tag, i1, i2, j1, j2 in matcher.get_opcodes():
        if tag != "equal":
            changed += max(i2 - i1, j2 - j1)
            continue
        for left, right in zip(a[i1:i2], b[j1:j2]):
            shift = max(shift, abs(left[1] - right[1]), abs(left[2] - right[2]))
            speakers += left[3] != right[3]
    numbers = other_numbers(whole, other)
    return {"words": changed, "shift": shift, "speakers": speakers, "identical": numbers is not None, "numbers": numbers or 0.0}


def stop_points(whole, duration, count):
    """(label, seconds): inside words, in the longest pauses, at the start and near the end."""
    rng = random.Random(1)
    timed = [w for w in words(whole) if w[2] - w[1] >= 0.1]
    gaps = sorted(((b[1] - a[2], (a[2] + b[1]) / 2) for a, b in zip(timed, timed[1:])), reverse=True)
    points = [("start", 0.05), ("start", 0.5), ("end", duration - 0.3), ("end", duration - 2.0)]
    points += [("word", (w[1] + w[2]) / 2) for w in rng.sample(timed, min(count, len(timed)))]
    points += [("pause", at) for _, at in rng.sample(gaps[: count * 2], min(count, len(gaps)))]
    return sorted(points, key=lambda point: point[1])


def crop(audio, start, target):
    with wave.open(audio) as source, wave.open(target, "wb") as out:
        out.setparams(source.getparams())
        source.setpos(min(int(start * source.getframerate()), source.getnframes()))
        out.writeframes(source.readframes(source.getnframes()))


def shifted(segments, by):
    def move(item):
        return {**item, "start": item["start"] + by, "end": item["end"] + by}

    return [{**move(s), **({"words": [move(w) for w in s["words"]]} if s.get("words") else {})} for s in segments]


def cut_and_join(server, fields, whole, at, scratch):
    """What continuing looks like with a start time alone: drop the last line, cut there, join."""
    kept = [segment for segment in whole if segment["end"] <= at][:-1]
    start = kept[-1]["end"] if kept else 0.0
    path = str(Path(scratch) / "tail.wav")
    crop(fields["path"], start, path)
    tail = Run(server.events({**fields, "path": path}))
    return kept + shifted(tail.segments, start)


def summary(name, results):
    if not results:
        return f"| {name} | 0 | | | | | |"
    total = sum(r["words"] for r in results)
    return (
        f"| {name} | {len(results)} | {sum(r['identical'] for r in results)} | {total} (worst {max(r['words'] for r in results)}) "
        f"| {max(r['shift'] for r in results):.2f} s | {sum(r['speakers'] for r in results)} "
        f"| {max(r['numbers'] for r in results):.1e} |"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--server", required=True)
    parser.add_argument("--old-server", help="a server from before checkpoints: same output, and it must ignore the fields")
    parser.add_argument("--model", required=True)
    parser.add_argument("--audio", required=True)
    parser.add_argument("--language", required=True)
    parser.add_argument("--vad", help="VAD model; every engine but Whisper needs it")
    parser.add_argument("--diarize", help="speaker model")
    parser.add_argument("--option", action="append", default=[], metavar="NAME=VALUE", help="another form field")
    parser.add_argument("--points", type=int, default=8, help="stops inside words, and as many in pauses")
    parser.add_argument("--kills", type=int, default=3, help="runs ended with SIGKILL partway, continued in a new process")
    parser.add_argument("--cuts", type=int, default=6, help="stops also tried by cutting the audio; 0 to skip")
    parser.add_argument("--every", action="store_true", help="also continue from every checkpoint there is")
    parser.add_argument("--no-gpu", action="store_true")
    args = parser.parse_args()

    fields = {"path": str(Path(args.audio).resolve()), "stream": "true", "language": args.language}
    fields |= {"vad_model": str(Path(args.vad).resolve())} if args.vad else {}
    fields |= {"diarize_model": str(Path(args.diarize).resolve())} if args.diarize else {}
    fields |= dict(option.split("=", 1) for option in args.option)
    with wave.open(args.audio) as source:
        duration = source.getnframes() / source.getframerate()
    start = lambda binary=args.server: Server(binary, args.model, args.no_gpu)
    checked = {**fields, "checkpoints": "true"}
    failures = []

    with tempfile.TemporaryDirectory() as scratch, start() as server:
        started = time.time()
        whole = Run(server.events(checked))
        seconds = time.time() - started
        assert whole.complete, whole.error
        natural = [compare(whole.segments, Run(server.events(fields)).segments)]
        with start() as fresh:
            natural.append(compare(whole.segments, Run(fresh.events(fields)).segments))

        points = stop_points(whole.segments, duration, args.points)
        if args.every:
            points += [("every", checkpoint[0]) for checkpoint in whole.checkpoints]
        by_checkpoint, joined, over = {}, {"start": [], "word": [], "pause": [], "end": [], "every": []}, 0
        for label, at in points:
            # A run stopped while the engine is at `at` has the last checkpoint before it.
            last = next((c for c in reversed(whole.checkpoints) if c[0] <= at), None)
            if last is None:
                over += 1
                continue
            if last[0] not in by_checkpoint:
                rest = Run(server.events({**checked, "resume_from": last[1]}))
                assert rest.complete and rest.resumed == last[0], rest.error
                by_checkpoint[last[0]] = compare(whole.segments, whole.segments[: last[2]] + rest.segments)
            joined[label].append(by_checkpoint[last[0]])

        killed = []
        for index in range(args.kills):
            victim = start()
            threading.Timer(seconds * (index + 1) / (args.kills + 1), victim.stop, [signal.SIGKILL]).start()
            part = Run(victim.events(checked))
            if victim.process.poll() is None:
                victim.stop()
            if part.complete or not part.checkpoints:
                continue
            _, state, count = part.checkpoints[-1]
            with start() as fresh:
                rest = Run(fresh.events({**checked, "resume_from": state}))
            assert rest.complete, rest.error
            killed.append(compare(whole.segments, part.segments[:count] + rest.segments))

        cuts = []
        for _, at in points[:: max(1, len(points) // args.cuts)] if args.cuts else []:
            cuts.append(compare(whole.segments, cut_and_join(server, fields, whole.segments, at, scratch)))

        refused = Run(server.events({**checked, "resume_from": whole.checkpoints[0][1], "language": "xx"}))
        if (refused.error or {}).get("code") != "cannot_resume":
            failures.append(f"another language was not refused: {refused.error}")

        if args.old_server:
            with start(args.old_server) as old:
                plain = Run(old.events(fields))
                if not compare(plain.segments, whole.segments)["identical"]:
                    failures.append(f"the output changed from the old server: {compare(plain.segments, whole.segments)}")
                ignored = Run(old.events({**checked, "resume_from": whole.checkpoints[-1][1]}))
                if ignored.resumed is not None or not compare(ignored.segments, plain.segments)["identical"]:
                    failures.append("the old server did not simply start over")

    gaps = [b[0] - a[0] for a, b in zip([(0.0,)] + whole.checkpoints, whole.checkpoints)]
    print(f"\n### {Path(args.model).name}, {Path(args.audio).name}, {' '.join(args.option) or 'default options'}")
    print(f"{duration:.0f} s of audio, {len(words(whole.segments))} words, {len(whole.segments)} segments, run took {seconds:.1f} s.")
    print(f"{len(whole.checkpoints)} checkpoints, at most {max(gaps):.1f} s of audio apart; {len(by_checkpoint)} tried. {over} stops came before the first.\n")
    print("| compared with the whole run | runs | identical | words changed | largest time shift | speakers changed | largest difference in `no_speech_prob` |")
    print("|---|---|---|---|---|---|---|")
    print(summary("another whole run", natural))
    for label, name in {"start": "right at the start", "word": "inside a word", "pause": "in a pause", "end": "near the end", "every": "at each checkpoint"}.items():
        print(summary(f"stopped {name}, continued", joined[label]))
    print(summary("engine killed, continued in a new one", killed))
    print(summary("audio cut at the stop and joined", cuts))
    continued = [*by_checkpoint.values(), *killed]
    if not all(r["identical"] for r in continued):
        failures.append("a continued transcript differs from the whole run")
    if any(r["numbers"] > JITTER for r in continued):
        failures.append("no_speech_prob differs by more than between whole runs: something is not carried over")
    for failure in failures:
        print(f"FAILED: {failure}")
    sys.exit(bool(failures))


if __name__ == "__main__":
    main()
