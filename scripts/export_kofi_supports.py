# /// script
# requires-python = ">=3.12"
# dependencies = [
#     "bs4==0.0.2",
#     "curl-cffi>=0.7",
# ]
# ///
import json
import re
from pathlib import Path
from curl_cffi import requests
from bs4 import BeautifulSoup

URL = "https://ko-fi.com/Feed/LoadPageFeed"
BUTTON_ID = "S6S2Z9ND2"

def fetch_page(session, page: int) -> str:
    r = session.get(
        URL,
        params={"buttonId": BUTTON_ID, "pageIndex": page},
        headers={
            "accept": "text/html, */*; q=0.01",
            "x-requested-with": "XMLHttpRequest",
            "referer": "https://ko-fi.com/thewh1teagle",
        },
        impersonate="chrome",
    )
    r.raise_for_status()
    return r.text


def parse(html: str):
    soup = BeautifulSoup(html, "html.parser")
    out = []
    for item in soup.select(".feeditem-unit"):
        out.append({
            # "id": item.get("data-feed-item-id"),
            "name": item.select_one(".feeditem-poster-name") and item.select_one(".feeditem-poster-name").text.strip(),
            "message": item.select_one(".caption-pdg") and item.select_one(".caption-pdg").text.strip(),
            "time_ago": item.select_one(".feeditem-time") and item.select_one(".feeditem-time").text.strip().lstrip("·").strip(),
        })
    return out


OUTPUT = Path(__file__).resolve().parent.parent / "website/src/data/supporters.json"
OWNER = "thewh1teagle"
# A phone number, an address or a link does not belong on the site, even if it is on the public page.
PRIVATE = re.compile(r"\d[\d\-\s]{7,}\d|@\w+\.|https?://")


def merge(items: list[dict]) -> int:
    """Add messages the site does not have yet at the end. The order and the featured ones stay as chosen by hand."""
    data = json.loads(OUTPUT.read_text(encoding="utf-8"))
    known = {(message["name"], message["text"]) for message in data["messages"]}
    added = 0
    for item in items:
        name, text = item["name"] or "", re.sub(r"\s+", " ", item["message"] or "").strip()
        if len(text) < 24 or name == OWNER or PRIVATE.search(text) or (name, text) in known:
            continue
        data["messages"].append({"name": name, "text": text})
        added += 1
    data["count"] = len(items)
    OUTPUT.write_text(json.dumps(data, ensure_ascii=False, indent="\t") + "\n", encoding="utf-8")
    return added


def main():
    all_items = []
    with requests.Session() as session:
        page = 0
        while True:
            print(f"Fetching page {page}...")
            html = fetch_page(session, page)
            items = parse(html)
            if not items:
                print(f"No items on page {page}, stopping.")
                break
            print(f"  Found {len(items)} items")
            all_items.extend(items)
            page += 1

    print(f"{len(all_items)} contributions, {merge(all_items)} new messages. Read them in {OUTPUT} before committing.")


if __name__ == "__main__":
    main()
