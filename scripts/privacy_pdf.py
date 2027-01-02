# /// script
# requires-python = ">=3.11"
# dependencies = ["markdown==3.10", "playwright==1.56.0"]
# ///
"""Make website/public/privacy_policy.pdf from privacy_policy.md, with the installed Chrome.

uv run scripts/privacy_pdf.py
"""

import re
from pathlib import Path

from markdown import markdown
from playwright.sync_api import sync_playwright

WEBSITE = Path(__file__).resolve().parent.parent / "website"
SOURCE = WEBSITE / "public/privacy_policy.md"
OUTPUT = WEBSITE / "public/privacy_policy.pdf"
FONT = WEBSITE / "node_modules/@fontsource-variable/inter/files/inter-latin-wght-normal.woff2"


def page_html() -> str:
    text = SOURCE.read_text(encoding="utf-8")
    title = re.search(r"^## (.+)$", text, re.M)
    updated = re.search(r"^_(.+)_$", text, re.M)
    if not title or not updated:
        raise SystemExit(f"{SOURCE} should start with a '## title' and an '_updated_' line")
    for part in (title, updated):
        text = text.replace(part[0], "", 1)
    body = markdown(re.sub(r"^---$", "", text, flags=re.M))
    return f"""<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Vibe {title[1]}</title><style>
@font-face {{ font-family: Inter; src: url({FONT.as_uri()}); font-weight: 100 900; }}
{(WEBSITE / "src/policy-print.css").read_text(encoding="utf-8")}</style></head><body>
<header><div class="sender"><img src="{(WEBSITE / "public/logo.svg").as_uri()}" alt="">Vibe</div>
<h1>{title[1]}</h1><p>{updated[1]}</p></header>{body}</body></html>"""


def main() -> None:
    # A file, not set_content: only a page opened from disk may load the font and the logo from disk.
    page_path = WEBSITE / "node_modules/.privacy-policy.html"
    page_path.write_text(page_html(), encoding="utf-8")
    try:
        with sync_playwright() as playwright:
            browser = playwright.chromium.launch(channel="chrome", headless=True)
            page = browser.new_page()
            page.goto(page_path.as_uri())
            page.evaluate("document.fonts.ready")
            page.pdf(path=OUTPUT, prefer_css_page_size=True, tagged=True)
            browser.close()
    finally:
        page_path.unlink()
    print(f"Wrote {OUTPUT}")


if __name__ == "__main__":
    main()
