#!/usr/bin/env -S uv run
# /// script
# requires-python = ">=3.11"
# dependencies = ["playwright"]
# ///
"""Look at the cards the way the maintainer will, in a headless Chrome that never takes focus.

  check.py OUT_DIR [ID ...] [--port 4480] [--size 1440x900]

Saves one screenshot per card and prints what did not work. Only looks: it never clicks a button.
"""
import argparse, sys
from pathlib import Path
from playwright.sync_api import sync_playwright

parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
parser.add_argument("out", type=Path)
parser.add_argument("ids", nargs="*")
parser.add_argument("--port", type=int, default=4480)
parser.add_argument("--size", default="1440x900")
args = parser.parse_args()
width, height = map(int, args.size.split("x"))
args.out.mkdir(parents=True, exist_ok=True)
failed = False
with sync_playwright() as p:
    browser = p.chromium.launch(channel="chrome", headless=True)
    page = browser.new_page(viewport={"width": width, "height": height}, color_scheme="dark")
    page.goto(f"http://127.0.0.1:{args.port}/")
    page.wait_for_function("state.v >= 0")
    for card in page.evaluate("state.cards.filter((card) => card.visual).map((card) => card.id)"):
        if args.ids and card not in args.ids:
            continue
        page.evaluate("(id) => go(id)", card)
        try:
            page.wait_for_function("!document.querySelector('.frame.loading')", timeout=60_000)
            page.wait_for_timeout(700)
        except Exception:
            print(f"{card}: the app did not start within a minute")
            failed = True
        file = args.out / (card.replace("/", "-") + ".png")
        page.screenshot(path=file)
        problems = page.evaluate("(id) => fetch('/api/state').then((r) => r.json()).then((s) => s.cards.find((c) => c.id === id)?.problems ?? [])", card)
        failed = failed or bool(problems)
        print(f"{card}: {'; '.join(problems) or 'ok'}  {file}")
    browser.close()
sys.exit(failed)
