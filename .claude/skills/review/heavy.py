#!/usr/bin/env python3
"""Keeps the maintainer's computer cool and quiet while many agents work on it.

  heavy.py CMD…        a build, a test suite, a linter: at low priority, one build and one frontend check at a time
  heavy.py --gpu CMD…  anything that runs a speech model: one at a time, then a pause to cool down

The slots are shared by every agent on the computer. A command that is started inside a slot needs no second one.
"""
import fcntl, os, subprocess, sys, tempfile, time

gpu = sys.argv[1:2] == ["--gpu"]
command = sys.argv[2 if gpu else 1:]
if not command:
    sys.exit(__doc__)
# Frontend checks are short, so they have a lane of their own and never wait behind a long build.
words = " ".join(command[:3])
lane = "gpu" if gpu else "web" if any(tool in words for tool in ("vitest", "tsc", "eslint", "prettier", "vite")) else "cpu"
held = os.environ.get("HEAVY", "")
inside = held == "gpu" or (held and not gpu)
if not inside:
    # The lock goes when this process ends, however it ends.
    slot = open(os.path.join(tempfile.gettempdir(), f"vibe-heavy-{lane}"), "w")
    fcntl.flock(slot, fcntl.LOCK_EX)
    os.nice(15)
began = time.time()
code = subprocess.call(command, env={**os.environ, "HEAVY": "gpu" if gpu or held == "gpu" else "cpu", "CARGO_BUILD_JOBS": "4", "VITEST_MAX_WORKERS": "3"})
if gpu and not inside:
    time.sleep(min(45, (time.time() - began) / 2))
sys.exit(code)
