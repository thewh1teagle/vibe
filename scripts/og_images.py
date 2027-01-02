# /// script
# requires-python = ">=3.11"
# dependencies = ["playwright==1.56.0"]
# ///
"""Draw the pictures a link to the site shows in a chat (website/public/og), with the installed Chrome.

uv run scripts/og_images.py
"""

from pathlib import Path

from playwright.sync_api import sync_playwright

WEBSITE = Path(__file__).resolve().parent.parent / "website"
OUTPUT = WEBSITE / "public/og"
FONT = WEBSITE / "node_modules/@fontsource-variable/inter/files/inter-latin-wght-normal.woff2"

STYLE = """
* { box-sizing: border-box; margin: 0; }
body { position: relative; width: 1200px; height: 630px; overflow: hidden; background: #fff; color: #1a1c1f; text-align: center;
  font-family: Inter; -webkit-font-smoothing: antialiased; }
body::before { content: ''; position: absolute; z-index: -1; inset: 0; background:
  radial-gradient(520px 400px at 150px 520px, #5b8def8c, #5b8def45 40%, #5b8def14 70%, transparent),
  radial-gradient(520px 400px at 1050px 500px, #b98de38c, #b98de345 40%, #b98de314 70%, transparent),
  radial-gradient(420px 220px at 960px 660px, #e8a87c80, transparent),
  radial-gradient(420px 220px at 260px 670px, #7cc5a080, transparent); }
.brand { display: flex; align-items: center; justify-content: center; gap: 14px; padding-top: 50px; font-size: 34px; font-weight: 600; letter-spacing: -0.02em; }
.brand img { width: 54px; height: 54px; }
h1 { margin-top: 30px; font-size: 94px; font-weight: 600; line-height: 1.04; letter-spacing: -0.045em; }
.sheet { width: 860px; margin: 48px auto 0; padding: 30px 34px; border-radius: 36px 36px 0 0; background: #fff; text-align: left; transform: perspective(1600px) rotateX(11deg);
  transform-origin: 50% 0; height: 420px; box-shadow: 0 0 0 1px #1a1c1f12, 0 34px 89px -34px #28285059; }
.row { display: flex; align-items: center; gap: 18px; color: #6d6d73; font-size: 20px; }
.pause { display: flex; align-items: center; justify-content: center; gap: 6px; width: 54px; height: 54px; border-radius: 50%; background: #1a1c1f; }
.pause i { width: 5px; height: 18px; border-radius: 1px; background: #fff; }
.bar { flex: 1; height: 5px; border-radius: 3px; background: linear-gradient(90deg, #1a1c1f 30%, #e7e7e9 30%); }
.line { margin: 10px -16px 0; padding: 14px 16px; border-radius: 24px; font-size: 30px; letter-spacing: -0.01em; }
.line small { display: flex; align-items: center; gap: 9px; margin-bottom: 4px; font-size: 19px; color: #6d6d73; }
.line b { color: #1a1c1f; font-weight: 600; }
.line small::before { content: ''; width: 11px; height: 11px; border-radius: 50%; background: var(--who); }
.playing { background: #5b8def17; }
.entry { display: flex; align-items: center; gap: 20px; padding: 19px 0; font-size: 29px; letter-spacing: -0.01em; }
.entry + .entry { border-top: 1px solid #ececee; }
.badge { width: 138px; flex: none; padding: 7px 0; border-radius: 99px; text-align: center; font-size: 20px; font-weight: 500; }
.languages { display: flex; flex-wrap: wrap; justify-content: center; gap: 14px; width: 1010px; margin: 46px auto 0; }
.languages span { padding: 13px 28px; border-radius: 99px; background: #ffffffd9; box-shadow: 0 0 0 1px #1a1c1f14, 0 8px 24px -12px #28285040; font-size: 29px; font-family: Inter, 'Helvetica Neue', sans-serif; }
"""

PLAYER = '<div class="row"><div class="pause"><i></i><i></i></div>0:07<div class="bar"></div>0:24</div>'


def line(name: str, time: str, text: str, color: str, playing: bool = False) -> str:
    return f'<div class="line {"playing" if playing else ""}" style="--who:{color}"><small><b>{name}</b> {time}</small>{text}</div>'


def entry(kind: str, text: str, color: str) -> str:
    return f'<div class="entry"><span class="badge" style="color:{color};background:{color}1f">{kind}</span>{text}</div>'


LANGUAGES = ["English", "Español", "עברית", "中文", "Français", "العربية", "Deutsch", "日本語", "हिन्दी", "Português", "Русский", "한국어", "Italiano", "Türkçe"]

PICTURES = {
    "home": "<h1>Transcribe on your own.</h1><div class='sheet'>"
    + PLAYER
    + line("Maya", "0:00", "Good morning, can you hear me?", "#5b8def")
    + line("Daniel", "0:04", "Morning! Loud and clear.", "#e8a87c", playing=True)
    + "</div>",
    "models": "<h1>Pick the model<br>for your language</h1><div class='languages'>" + "".join(f"<span>{name}</span>" for name in LANGUAGES) + "</div>",
    "changelog": "<h1>What’s new in Vibe</h1><div class='sheet'>"
    + entry("New", "Features that just arrived", "#047857")
    + entry("Improved", "Things that now work better", "#0369a1")
    + entry("Fixed", "Problems that are gone", "#92400e")
    + "</div>",
}


def main() -> None:
    # A file, not set_content: only a page opened from disk may load the font and the logo from disk.
    page_path = WEBSITE / "node_modules/.og.html"
    try:
        with sync_playwright() as playwright:
            browser = playwright.chromium.launch(channel="chrome", headless=True)
            page = browser.new_page(viewport={"width": 1200, "height": 630})
            for name, body in PICTURES.items():
                page_path.write_text(
                    f'<!doctype html><meta charset="utf-8"><style>@font-face {{ font-family: Inter; src: url({FONT.as_uri()}); font-weight: 100 900; }}{STYLE}</style>'
                    f'<div class="brand"><img src="{(WEBSITE / "public/logo.svg").as_uri()}">Vibe</div>{body}',
                    encoding="utf-8",
                )
                page.goto(page_path.as_uri())
                page.evaluate("document.fonts.ready")
                page.screenshot(path=OUTPUT / f"{name}.png")
                print(f"Wrote {OUTPUT / name}.png")
            browser.close()
    finally:
        page_path.unlink(missing_ok=True)


if __name__ == "__main__":
    main()
