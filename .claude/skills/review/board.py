#!/usr/bin/env -S uv run
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""The review board: one visual card per PR, and the maintainer's clicks back to the session.

  board.py serve [--port 4480]      run the board (background)
  board.py put FILE|-               add or update cards (JSON object or list); see SKILL.md
  board.py ask TEXT A B [--why T]   a question that stays in view until answered; the first answer is the advised one
  board.py answered PART [ANSWER]   close the open question containing PART, settled elsewhere
  board.py say TEXT                 a note in the talk
  board.py set ID STATUS [--say T] [--options A B]  idea | working | ready | fixing | merged | closed, with a short reply
  board.py wait                     block until the maintainer clicks; prints one JSON line per click
  board.py show                     one line per card, with scene problems
  board.py new [--lang he] [--title T]   archive the current round and start another

State lives next to the skill, in data/ of the main checkout, which ignores itself in git. --dir DIR uses another folder, for trying things out.
"""
import argparse, base64, fcntl, hashlib, html, json, mimetypes, os, re, shutil, subprocess, sys, tempfile, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

HERE = Path(__file__).resolve().parent
COMMON = Path(subprocess.check_output(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=HERE, text=True).strip())
REPO = COMMON.parent  # the main checkout, also when run from a worktree
DIR = REPO / ".claude/skills/review/data"
STATUSES = ("idea", "working", "ready", "fixing", "approved", "later", "merged", "closed")
UNDO_SECONDS = 4
# Limits are the point of the board: a card is looked at, not read.
LIMITS = {"why": 40, "title": 60, "impact": 90, "note": 90, "q": 70, "a": 180, "reply": 400, "say": 40, "chip": 34, "changed": 90,
          "verdict": 90, "question": 90, "because": 200, "what": 60, "instead": 60, "cost": 80, "replies": 44}
NOTE_KINDS = ("library", "data", "deploy", "risk")
LEVELS = ("ok", "look", "stop")


# ---- state -----------------------------------------------------------------------------------

def read():
    path = DIR / "board.json"
    return json.loads(path.read_text()) if path.exists() else {"lang": "en", "title": "", "v": 0, "cards": [], "events": []}


def update(change):
    """Read, change and write under a lock: the server and the command line both write."""
    DIR.mkdir(parents=True, exist_ok=True)
    with open(DIR / ".lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        state = read()
        before = json.dumps(state)
        result = change(state)
        if json.dumps(state) != before:
            state["v"] += 1
            tmp = DIR / "board.tmp"
            tmp.write_text(json.dumps(state, ensure_ascii=False, indent=1))
            os.replace(tmp, DIR / "board.json")
        return result


def find(state, card_id):
    return next((card for card in state["cards"] if card["id"] == card_id), None)


def undelivered(event, card_id):
    """An approval of this card that `wait` has not handed over yet."""
    return event.get("id") == card_id and event["do"] == "merge" and not event.get("sent")


def withdraw(state, card_id):
    state["events"] = [event for event in state["events"] if not undelivered(event, card_id)]


def work(state, card, minutes):
    """An agent is on this card, for about this long. What it really took corrects the next forecasts."""
    now, old = time.time(), card.pop("work", None)
    if minutes:
        card["work"] = {"at": now, "minutes": minutes}
    elif old and now - old["at"] > 60:
        state["pace"] = [*state.get("pace", []), round((now - old["at"]) / 60 / old["minutes"], 2)][-15:]


def move(state, card, status):
    """The session sets a status. An approval it has not received yet stays on the card, with its
    undo: the screen must not ask for a click that is already on its way."""
    if status not in ("approved", "merged", "closed") and any(undelivered(e, card["id"]) for e in state["events"]):
        card["was"] = status
        return
    card["status"] = status
    if status not in ("working", "fixing"):
        work(state, card, None)
    if status != "approved":
        card.pop("queued", None)


def check(card):
    problems = []

    def limit(kind, text, where):
        if len(str(text)) > LIMITS[kind]:
            problems.append(f"{where}: {len(text)} characters, the limit is {LIMITS[kind]}")

    if not re.fullmatch(r"[\w./-]{1,80}", card.get("id", "")):
        problems.append("id: use the branch name")
    for key in ("why", "title", "impact", "changed"):
        limit(key, card.get(key, ""), key)
    for note in card.get("notes", []):
        if note.get("kind") not in NOTE_KINDS:
            problems.append(f"note kind: one of {', '.join(NOTE_KINDS)}")
        limit("note", note.get("text", ""), "note")
    if card.get("status") == "ready" and not (card.get("verdict") and card.get("decisions")):
        problems.append("ready needs a verdict and decisions from a critic that did not write the PR")
    if card.get("status") in ("ready", "idea") and not card.get("why"):
        problems.append("why: say in a few words why this is worth doing")
    if card.get("status") == "idea" and not (card.get("plan") and card.get("minutes")):
        problems.append("an idea needs a plan and minutes")
    for item in card.get("plan", []):
        limit("what", item.get("what", ""), "plan"); limit("cost", item.get("cost", ""), "plan cost")
    if card.get("verdict"):
        limit("verdict", card["verdict"].get("text", ""), "verdict")
    for item in ([card["verdict"]] if card.get("verdict") else []) + card.get("decisions", []):
        if item.get("level") not in LEVELS:
            problems.append(f"level: one of {', '.join(LEVELS)}")
    for item in card.get("decisions", []):
        for key in ("what", "instead", "cost"):
            limit(key, item.get(key, ""), key)
        if not re.fullmatch(r"[^:]+:\d+(-\d+)?", item.get("at", "")):
            problems.append(f"decision '{item.get('what')}': at must be path:from-to")
    for text in card.get("replies", []):
        limit("replies", text, "reply")
    for item in card.get("qa", []):
        limit("q", item["q"], "question"); limit("a", item["a"], "answer")
    for count, key in ((3, "notes"), (4, "qa"), (4, "decisions"), (4, "plan"), (4, "replies")):
        if len(card.get(key, [])) > count:
            problems.append(f"{key}: at most {count}, keep the ones that could change the decision")
    visual = card.get("visual") or {}
    for side in ("before", "after"):
        for chip in visual.get(side, []) if visual.get("type") == "flow" else []:
            limit("chip", chip, f"{side} step")
        if visual.get("type") == "flow" and len(visual.get(side, [])) > 5:
            problems.append(f"{side}: at most 5 steps")
    for mark in visual.get("marks", []):
        limit("say", mark["say"], "arrow label")
    if len(visual.get("marks", [])) > 3:
        problems.append("marks: at most 3 arrows")
    if visual and visual.get("type") not in ("app", "flow", "text"):
        problems.append("visual.type: app, flow or text")
    return problems


def host_name(card_id):
    """A hostname label per card, so each side of each card has storage of its own."""
    return re.sub(r"[^a-z0-9]+", "-", card_id.lower()).strip("-")[:40] + "-" + hashlib.sha1(card_id.encode()).hexdigest()[:6]


# ---- running the real app, before and after --------------------------------------------------

SOURCES = ("desktop", "i18n", "design", "website/public/models.json")
SLOTS = threading.Semaphore(2)  # the agents need the machine too
LOCKS = {}
SEEN = set()
FAILED = {}


def git(*args):
    return subprocess.check_output(["git", *args], cwd=REPO, text=True, errors="replace").strip()


def build_key(sha):
    """What goes into the build: everything in SOURCES but the Rust side."""
    lines = git("ls-tree", f"{sha}:desktop").splitlines() + [git("rev-parse", f"{sha}:{path}") for path in SOURCES[1:]]
    return hashlib.sha1("\n".join(line for line in lines if not line.endswith("\tsrc-tauri")).encode()).hexdigest()[:16]


def build(sha):
    """The frontend of a commit as static files, with Tauri mocked. Cached by content."""
    key = build_key(sha)
    out = DIR / "builds" / key
    if (out / "index.html").exists():
        return out
    with LOCKS.setdefault(key, threading.Lock()), SLOTS:
        if (out / "index.html").exists():
            return out
        if key in FAILED:
            raise RuntimeError(FAILED[key])
        # Outside the repo: Tailwind skips gitignored folders, and would find no classes in data/.
        with tempfile.TemporaryDirectory(prefix="vibe-review-") as tmp:
            archive = subprocess.Popen(["git", "archive", sha, *SOURCES], cwd=REPO, stdout=subprocess.PIPE)
            subprocess.run(["tar", "-x", "-f", "-", "-C", tmp, "--exclude", "desktop/src-tauri"], stdin=archive.stdout, check=True)
            desktop = Path(tmp) / "desktop"
            (desktop / "node_modules").symlink_to(REPO / "desktop/node_modules")
            # Development mode is what turns the mock on.
            result = subprocess.run(
                ["nice", "-n", "10", "node_modules/.bin/vite", "build", "--mode", "development", "--minify", "false", "--logLevel", "error", "--base", "./", "--outDir", str(Path(tmp) / "out")],
                cwd=desktop, env={**os.environ, "NODE_ENV": "development"}, capture_output=True, text=True)
            if result.returncode:
                FAILED[key] = (result.stderr or result.stdout)[-1500:]
                raise RuntimeError(FAILED[key])
            out.parent.mkdir(parents=True, exist_ok=True)
            shutil.move(Path(tmp) / "out", out)
    return out


def side_sha(card, side):
    if side == "after":
        return card["sha"]
    return base_of(card)


def base_of(card):
    """Where the PR starts. `on` names the branch it is stacked on when GitHub does not know."""
    return git("merge-base", card["sha"], f"origin/{card.get('on') or card.get('target') or 'main'}")


# ---- what the diff itself says, so a card cannot leave it out -----------------------------------

FACTS = {}
AREAS = (("tests", r"(\.test\.|/tests?/|_test\.)"), ("text", r"^(i18n|docs)/|\.md$"), ("lock", r"(Cargo\.lock|pnpm-lock\.yaml)$"),
         ("ci", r"^\.github/"), ("website", r"^website/"), ("engine", r"^server/"), ("rust", r"\.rs$"), ("ui", r"^desktop/src/"))
# Lines a maintainer wants to hear about even when everybody calls the PR small.
ALARMS = (("library", r"(^|/)(Cargo\.toml|package\.json)$", r'^\+\s*"?([\w@/-]+)"?\s*[=:]\s*["{].*\d'),
          ("permission", r"capabilities/.*\.json$|Info\.plist$|\.entitlements$", r'^\+\s*(?:<key>)?"?([\w:.-]+)'),
          ("unsafe", r"\.rs$", r"^\+.*\b(unsafe)\s*(?:\{|fn|impl|extern)"),
          ("setting", r"config-keys\.ts$", r"^\+\s*\w+: '([\w.]+)'"),
          ("network", r"\.(rs|ts|tsx|sh|yml)$", r"^\+(?!\s*//).*https?://(?!example\.|[\w.]*localhost)([\w.-]+\.[a-z]{2,})"))


def facts(card):
    key = (card["sha"], card.get("on"), card.get("target"))
    if key not in FACTS:
        span = f"{base_of(card)}..{card['sha']}"
        areas, alarms = {}, {}
        for line in git("diff", "--numstat", "--no-renames", span).splitlines():
            added, removed, path = line.split("\t")
            area = next((name for name, pattern in AREAS if re.search(pattern, path)), "other")
            lines = areas.setdefault(area, [0, 0])
            lines[0] += int(added) if added != "-" else 0
            lines[1] += int(removed) if removed != "-" else 0
        path, old = "", set()
        for line in git("diff", "-U0", "--no-renames", span).splitlines():
            if line.startswith("+++ "):
                path = line[6:]
            elif re.search(r"(\.test\.|/tests?/|^i18n/|^docs/)", path):
                continue
            else:
                for name, where, what in ALARMS:
                    if re.search(where, path):
                        if line.startswith("-") and (match := re.search(what, "+" + line[1:])):
                            old.add((name, match[1]))
                        elif match := re.search(what, line):
                            found = alarms.setdefault(name, {})
                            found[match[1]] = found.get(match[1], 0) + 1
        alarms = {name: {k: n for k, n in found.items() if (name, k) not in old} for name, found in alarms.items()}
        FACTS[key] = {"areas": areas, "alarms": {name: found for name, found in alarms.items() if found}}
    return FACTS[key]


def code(card, at):
    """The lines a decision points at, as a diff against the base: what was removed shows too."""
    path, _, span = at.rpartition(":")
    first, _, last = span.partition("-")
    first, last = int(first), int(last or first)
    rows, number, inside = [], 0, False
    for line in git("diff", "-U100000", "--no-renames", f"{base_of(card)}..{card['sha']}", "--", path).splitlines():
        if line.startswith("@@"):
            inside = True
        elif inside and line[:1] in " +-":
            number += line[0] != "-"
            if first <= number + (line[0] == "-") <= last:
                rows.append([line[0], number, line[1:]])
    return rows[:60]


# ---- GitHub, without spending the session's tokens -------------------------------------------

def sync():
    fields = "number,baseRefName,headRefName,headRefOid,state,mergeable,statusCheckRollup,additions,deletions,isCrossRepository"
    raw = subprocess.run(["gh", "pr", "list", "--state", "all", "--limit", "80", "--json", fields], cwd=REPO, capture_output=True, text=True)
    if raw.returncode:
        return
    pulls = {}
    for pull in json.loads(raw.stdout):
        # A fork can name its branch like one of ours, and a build runs the code of its PR on this machine.
        if not pull["isCrossRepository"]:
            pulls.setdefault(pull["headRefName"], pull)

    def change(state):
        for card in state["cards"]:
            pull = pulls.get(card["id"])
            if not pull:
                continue
            checks = [(c.get("conclusion") or c.get("state") or "").upper() for c in pull["statusCheckRollup"] or []]
            ci = "none" if not checks else "fail" if {"FAILURE", "ERROR", "TIMED_OUT", "CANCELLED", "STARTUP_FAILURE", "ACTION_REQUIRED"} & set(checks) else "wait" if {"", "PENDING"} & set(checks) else "ok"
            if card.get("sha") and card["sha"] != pull["headRefOid"]:
                if card["status"] == "approved" and not card.get("queued"):
                    card["status"] = "ready"  # approved another version
                    withdraw(state, card["id"])
            card.update(pr=pull["number"], sha=pull["headRefOid"], target=pull["baseRefName"], ci=ci, conflict=pull["mergeable"] == "CONFLICTING",
                        size=pull["additions"] + pull["deletions"])
            if card.get("verdict"):
                card.setdefault("judged", card["sha"])
            if pull["state"] == "MERGED":
                card["status"] = "merged"
            elif pull["state"] == "CLOSED":
                card["status"] = "closed"

    update(change)
    have = {card["sha"] for card in read()["cards"] if card.get("sha")}
    missing = [sha for sha in have if subprocess.run(["git", "cat-file", "-e", sha], cwd=REPO, capture_output=True).returncode]
    if missing:
        # With main, or a PR that merged it in would be compared to an old one.
        subprocess.run(["git", "fetch", "-q", "origin", "main", *missing], cwd=REPO, capture_output=True)


def try_build(card, side):
    try:
        build(side_sha(card, side))
    except Exception as error:  # shown when the card is opened
        if str(error) not in SEEN:
            SEEN.add(str(error))
            print(f"build {card['id']} {side}:", str(error)[:300], file=sys.stderr, flush=True)


def background():
    while True:
        try:
            sync()
            for card in read()["cards"]:
                if (card.get("visual") or {}).get("type") == "app" and card.get("sha") and card["status"] not in ("merged", "closed"):
                    for side in ("before", "after"):
                        threading.Thread(target=try_build, args=(card, side), daemon=True).start()
        except Exception as error:  # the board keeps working; the next round tries again
            print("background:", str(error)[-300:], file=sys.stderr, flush=True)
        time.sleep(30)


def keep_image(data):
    """Saves a pasted screenshot and returns its name, or None when it is not a PNG or JPEG."""
    try:
        raw = base64.b64decode(str(data).partition(",")[2], validate=True)
    except ValueError:
        return None
    kind = "png" if raw.startswith(b"\x89PNG\r\n") else "jpg" if raw.startswith(b"\xff\xd8\xff") else None
    if not kind:
        return None
    (DIR / "images").mkdir(parents=True, exist_ok=True)
    name = f"{time.time_ns()}.{kind}"
    (DIR / "images" / name).write_bytes(raw)
    return name


# ---- server ----------------------------------------------------------------------------------

class Handler(BaseHTTPRequestHandler):
    def reply(self, code, body=b"", kind="application/json"):
        if not isinstance(body, bytes):
            body = json.dumps(body, ensure_ascii=False).encode()
        self.send_response(code)
        self.send_header("Content-Type", kind + ("" if kind.startswith(("image", "audio", "font")) else "; charset=utf-8"))
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        if self.on_board():  # a PR in its frame cannot put the board in a frame and steal a click
            self.send_header("Content-Security-Policy", "frame-ancestors 'none'")
        self.end_headers()
        self.wfile.write(body)

    def host(self):
        return self.headers.get("Host", "").split(":")[0]

    def on_board(self):
        return self.host() == "127.0.0.1"

    def do_GET(self):
        path = self.path.split("?")[0]
        if self.host().endswith(".localhost"):
            return self.app(path)
        if not self.on_board():
            return self.reply(404)
        if path == "/":
            return self.reply(200, (HERE / "board.html").read_bytes(), "text/html")
        if path == "/api/state":
            state = read()
            beat = DIR / ".listening"
            hosts = {card["id"]: host_name(card["id"]) for card in state["cards"]}
            listening = beat.exists() and time.time() - beat.stat().st_mtime < 5
            about = {}
            for card in state["cards"]:
                if card.get("sha"):
                    try:
                        about[card["id"]] = facts(card)
                    except subprocess.CalledProcessError:
                        pass  # not fetched yet
            return self.reply(200, {"facts": about, **{k: state[k] for k in ("lang", "title", "v", "cards")}, "talk": state.get("talk", []), "pace": state.get("pace", []), "now": time.time(), "hosts": hosts, "listening": listening,
                                     "unsent": [event.get("id") for event in state["events"] if not event.get("sent")]})
        if path.startswith("/image/"):
            file = DIR / "images" / Path(path).name
            return self.reply(200, file.read_bytes(), mimetypes.guess_type(file.name)[0]) if file.is_file() else self.reply(404)
        if path == "/api/code":
            query = parse_qs(urlsplit(self.path).query)
            card = find(read(), query["id"][0])
            # Only places a card already names, so the page cannot be used to read other files.
            if card and query["at"][0] in [item["at"] for item in card.get("decisions", [])]:
                return self.reply(200, code(card, query["at"][0]))
        self.reply(404)

    def app(self, path):
        """<side>--<card>.localhost serves that card's build, with its scene injected."""
        side, _, name = self.host().removesuffix(".localhost").partition("--")
        card = next((c for c in read()["cards"] if host_name(c["id"]) == name), None)
        if not card or side not in ("before", "after") or not card.get("sha"):
            return self.reply(404)
        try:
            root = build(side_sha(card, side)).resolve()
        except Exception as error:
            # Reported like a broken scene, so the agent sees it and the frame does not wait forever.
            failed = json.dumps({"done": True, "rects": [], "problems": [f"build failed ({side}): {str(error)[:200]}"]}).replace("<", "\\u003c")
            page = f"<pre>{html.escape(str(error)[:1500])}</pre><script>parent.postMessage({failed}, '*')</script>"
            return self.reply(500, page.encode(), "text/html")
        file = (root / path.lstrip("/")).resolve()
        if path == "/":
            scene = json.dumps({"id": card["id"], "side": side, **card["visual"]}).replace("<", "\\u003c")
            page = (root / "index.html").read_text()
            inject = f"<script>window.__scene={scene}</script><script>{(HERE / 'scene.js').read_text()}</script>"
            return self.reply(200, page.replace("<head>", "<head>" + inject, 1).encode(), "text/html")
        if not file.is_relative_to(root) or not file.is_file():
            return self.reply(404)
        self.reply(200, file.read_bytes(), mimetypes.guess_type(file.name)[0] or "application/octet-stream")

    def do_POST(self):
        # The custom header forces a preflight, which is never granted: another site, or a PR's own
        # code running in a frame, cannot click Merge.
        size = int(self.headers.get("Content-Length", 0))
        if not self.on_board() or self.headers.get("X-Board") != "1" or self.path != "/api/act" or size > 12_000_000:
            return self.reply(403)
        act = json.loads(self.rfile.read(size))
        image = keep_image(act["image"]) if act.get("image") else None
        if act.get("image") and not image:
            return self.reply(400)
        shown = {"image": image} if image else {}
        sent = {"image": str(DIR / "images" / image)} if image else {}

        def change(state):
            kind, now = act.get("do"), time.time()
            if kind in ("chat", "reply"):  # the talk about the whole round
                talk, text = state.setdefault("talk", []), str(act.get("text", "")).strip()[:4000]
                if not text and not image:
                    return 400
                event = {"do": kind, "text": text, "at": now, **sent}
                if kind == "reply":
                    line = talk[act["line"]] if isinstance(act.get("line"), int) and 0 <= act["line"] < len(talk) else {}
                    # The place in the talk moves when another question is answered, so the words must fit too.
                    if not is_open(line) or act.get("question") != line["text"] or (text not in line["options"] and not act.get("typed")):
                        return 409
                    event["question"] = line["text"]
                    if text in line["options"]:
                        line["choice"] = text
                    else:
                        line["closed"] = True
                    talk.remove(line)
                    talk.append(line)  # the talk reads in the order things were said
                    if line.get("closed"):
                        talk.append({"who": "you", "text": text, **shown})
                else:
                    talk.append({"who": "you", "text": text, **shown})
                state["events"].append(event)
                return 200
            card = find(state, act.get("id"))
            if not card:
                return 404
            if kind == "scene":
                card["problems"] = [str(p)[:120] for p in act.get("problems", [])][:5]
                return 200
            if kind == "undo":
                if not any(undelivered(e, card["id"]) for e in state["events"]):
                    return 409  # already on its way
                withdraw(state, card["id"])
                card["status"] = card.pop("was", "ready")
                card.pop("queued", None)
                return 200
            if kind == "later":
                card["status"] = "later" if card["status"] != "later" else "ready" if card.get("sha") else "idea"
                return 200
            event = {"do": kind, "id": card["id"], "pr": card.get("pr"), "at": now}
            base = find(state, card.get("on") or card.get("target"))
            if kind in ("merge", "check", "comment") and base and base["status"] != "merged":
                event["after"] = base["id"]  # merging this one first would take that one in with it
            if kind == "merge":
                # What was on screen is what gets merged, and nothing newer.
                if (card.get("verdict") or {}).get("level") not in ("ok", "look") or act.get("sha") != card.get("sha") or card["status"] not in ("ready", "later", "fixing"):
                    return 409
                event["sha"] = card["sha"]
                card.pop("queued", None)
                # Something has to happen first: the PR below it, a conflict, a fix. The approval waits for it.
                if card["status"] == "fixing" or card.get("conflict") or (base and base["status"] != "merged"):
                    event["when_ready"] = card["queued"] = True
                card.update(was=card["status"], status="approved")
            elif kind == "check":
                # Approves what comes out of one more review, so it needs no commit.
                if card["status"] not in ("ready", "later") or not card.get("sha"):
                    return 409
                event["sha"] = card["sha"]
                card.setdefault("thread", []).append({"who": "you", "text": str(act.get("text", ""))[:80]})
                card.update(status="fixing", asked=card["thread"][-1]["text"])
            elif kind == "start":
                if card["status"] not in ("idea", "later") or not card.get("plan"):
                    return 409
                card["status"] = "working"
                if card.get("ask", {}).get("choice"):
                    event["choice"] = card["ask"]["choice"]
            elif kind == "comment" and (image or str(act.get("text", "")).strip()):
                withdraw(state, card["id"])  # "wait, not yet" right after a click: the card asks for approval again
                event["sha"] = card.get("sha")
                event.update(text=str(act.get("text", "")).strip()[:4000], **sent)
                card.setdefault("thread", []).append({"who": "you", "text": event["text"], **shown})
                card["asked"] = event["text"][:160] or "image"  # stays on the card until it is merged
                card["status"] = card["status"] if card["status"] in ("working", "idea", "merged", "closed") else "fixing"
            elif kind == "answer" and act.get("choice") in card.get("ask", {}).get("options", []):
                card["ask"]["choice"] = event["choice"] = act["choice"]
                event["question"] = card["ask"]["q"]
            else:
                return 400
            state["events"].append(event)
            return 200

        self.reply(update(change), {})

    def log_message(self, *args):
        pass


# ---- commands --------------------------------------------------------------------------------

def put(source):
    cards = json.loads(sys.stdin.read() if source == "-" else Path(source).read_text())
    cards = cards if isinstance(cards, list) else [cards]
    known = {card["id"]: card for card in read()["cards"]}
    problems = [f"{card.get('id')}: {problem}" for card in cards for problem in check({**known.get(card.get("id"), {}), **card})]
    if problems:
        sys.exit("nothing saved\n" + "\n".join(problems))

    def change(state):
        for card in cards:
            old = find(state, card["id"])
            if card.get("changed"):  # said in the chat of the card, where it was asked for
                card["thread"] = [*((old or {}).get("thread") or []), {"who": "agent", "text": card.pop("changed")}]
            if old:
                status = card.pop("status", None)
                old.update(card)
                if status:
                    move(state, old, status)
                old.pop("problems", None)
                if "verdict" in card:
                    old.pop("judged", None)  # judged again
            else:
                state["cards"].append({"status": "working", **card})

    update(change)
    print(f"saved {len(cards)}")


def set_status(card_id, status, say, options=(), minutes=None):
    if len(say) > LIMITS["reply"]:
        sys.exit(f"--say: {len(say)} characters, at most {LIMITS['reply']}")

    def change(state):
        card = find(state, card_id) or sys.exit(f"no card {card_id}")
        move(state, card, status)
        if minutes:
            work(state, card, minutes)
        if say:
            card.setdefault("thread", []).append({"who": "agent", "text": say, **({"options": options} if options else {})})
    update(change)


def say(text, options):
    def change(state):
        state.setdefault("talk", []).append({"who": "agent", "text": text, **({"options": options} if options else {})})
    update(change)


def ask(question, options, why):
    """A question stays in view until it is answered, so it is short, and the advice is its first answer."""
    if len(question) > LIMITS["question"] or len(why) > LIMITS["because"] or not 2 <= len(options) <= 4 or len(set(options)) < len(options):
        sys.exit(f"a question of at most {LIMITS['question']} characters, --why of at most {LIMITS['because']}, and 2 to 4 different answers")

    def change(state):
        if any(is_open(line) and line["text"] == question for line in state.get("talk", [])):
            sys.exit("this question is already open")
        state.setdefault("talk", []).append({"who": "agent", "text": question, "options": options, "pick": options[0], **({"why": why} if why else {})})
    update(change)


def is_open(line):
    return bool(line.get("options")) and not line.get("choice") and not line.get("closed")


def answered(part, answer):
    """It was settled somewhere else, or no longer matters."""
    def change(state):
        found = [line for line in state.get("talk", []) if is_open(line) and part in line["text"]]
        if len(found) != 1:
            sys.exit(f"{len(found)} open questions contain that")
        found[0].update({"choice": answer} if answer in found[0]["options"] else {"closed": True, "gone": True})
    update(change)


def wait():
    """Undelivered clicks are kept in the file, so nothing is lost while nobody waits."""
    me = f"{os.getpid()} {time.time()}"
    DIR.mkdir(parents=True, exist_ok=True)
    (DIR / ".waiter").write_text(me)

    def take(state):
        # A forgotten older waiter must not swallow a click that nobody would then see.
        if (DIR / ".waiter").read_text() != me:
            sys.exit("another wait took over")
        ready = [e for e in state["events"] if not e.get("sent") and (e["do"] != "merge" or time.time() - e["at"] > UNDO_SECONDS)]
        for event in ready:
            event["sent"] = True
        return [dict(event) for event in ready]

    while True:
        if (DIR / ".waiter").read_text() != me:
            sys.exit("another wait took over")
        (DIR / ".listening").touch()
        if any(not e.get("sent") for e in read()["events"]):
            events = update(take)
            for event in events:
                print(json.dumps({k: v for k, v in event.items() if k not in ("sent", "at")}, ensure_ascii=False))
            if events:
                return
        time.sleep(1)


def show():
    for card in read()["cards"]:
        problems = "  !! " + "; ".join(card["problems"]) if card.get("problems") else ""
        print(f"{card['status']:9} #{card.get('pr') or '-':<5} ci:{card.get('ci', '-'):5}{' CONFLICT' if card.get('conflict') else ''} {card['id']}  {card.get('title', '')}{problems}")
    for line in filter(is_open, read().get("talk", [])):
        print(f"question  {line['text']}  {line['options']}")


def new(lang, title):
    def change(state):
        if any(not event.get("sent") for event in state["events"]):
            sys.exit("there are clicks nobody has read: run wait first")
        if (DIR / "board.json").exists():
            shutil.copy(DIR / "board.json", DIR / f"board-{time.strftime('%Y%m%d-%H%M%S')}.json")
        version = state["v"]
        state.clear()
        state.update(lang=lang, title=title, v=version, cards=[], events=[])

    update(change)


def main():
    global DIR
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--dir", type=Path)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("serve").add_argument("--port", type=int, default=4480)
    commands.add_parser("put").add_argument("file")
    setter = commands.add_parser("set")
    sayer = commands.add_parser("say"); sayer.add_argument("text"); sayer.add_argument("options", nargs="*")
    asker = commands.add_parser("ask"); asker.add_argument("text"); asker.add_argument("options", nargs="+"); asker.add_argument("--why", default="")
    closer = commands.add_parser("answered"); closer.add_argument("part"); closer.add_argument("answer", nargs="?", default="")
    setter.add_argument("id"); setter.add_argument("status", choices=STATUSES); setter.add_argument("--say", default="")
    setter.add_argument("--options", nargs="+", default=[], help="answers the maintainer can click")
    setter.add_argument("--minutes", type=float, help="an agent starts on it now and needs about this long")
    commands.add_parser("wait"); commands.add_parser("show")
    starter = commands.add_parser("new")
    starter.add_argument("--lang", default="en"); starter.add_argument("--title", default="")
    args = parser.parse_args()
    DIR = (args.dir or DIR).resolve()
    DIR.mkdir(parents=True, exist_ok=True)
    (DIR / ".gitignore").write_text("*\n")  # nothing here is ever committed
    if args.command == "serve":
        server = ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
        threading.Thread(target=background, daemon=True).start()
        print(f"http://127.0.0.1:{args.port}/", flush=True)
        server.serve_forever()
    elif args.command == "put": put(args.file)
    elif args.command == "say": say(args.text, args.options)
    elif args.command == "ask": ask(args.text, args.options, args.why)
    elif args.command == "answered": answered(args.part, args.answer)
    elif args.command == "set": set_status(args.id, args.status, args.say, args.options, args.minutes)
    elif args.command == "wait": wait()
    elif args.command == "show": show()
    else: new(args.lang, args.title)


if __name__ == "__main__":
    main()
