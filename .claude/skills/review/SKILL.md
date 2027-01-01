---
name: review
description: Show open PRs on a live local board where the maintainer sees each change before and after in the running app, with arrows, and merges or comments with one click that comes back to this session. Use when PRs are ready for the maintainer to review, when several agents are producing PRs, or when the user asks for a review page or invokes /review.
---

# Review board

The maintainer does not read reports. They look at a card for a few seconds and click. Everything
about a PR goes on its card, not in chat. A card answers two questions: what changes for users, and is there a
bad decision inside. Whoever wrote the PR cannot answer the second one, so a separate critic does.

```
B=.claude/skills/review/board.py
uv run $B new --lang he --title "January round"   # a new round; the old one is archived
uv run $B serve                                   # in the background; http://127.0.0.1:4480/
uv run $B put cards.json                          # add or update cards, any time
uv run .claude/skills/review/check.py <scratch>   # screenshots in a hidden Chrome; look at them
uv run $B wait                                    # in the background; exits when the user clicks
```

Open the page with `preview_start` (url) or give the link. It updates itself within a second. The
server reads PR number, commit, CI, conflicts and merges from GitHub by branch name; never type those.

## Cards

`id` is the branch name. Write in the user's language. Put the most important card first.

```json
{"id": "feat/copy-transcript", "status": "ready",
 "why": "Everybody asks for this",
 "title": "A Copy button for transcripts",
 "impact": "One click instead of three",
 "visual": {"type": "app", "steps": ["click text=interview"],
            "marks": [{"at": "button[aria-keyshortcuts]", "say": "New: copy"},
                      {"side": "before", "at": "text=Export", "say": "Today: three clicks"}]},
 "verdict": {"level": "ok", "text": "Nothing surprising"},
 "decisions": [{"level": "look", "what": "Copies through the Tauri plugin", "instead": "navigator.clipboard",
                "cost": "Does nothing in the phone page", "at": "desktop/src/lib/copy.ts:12-30"}],
 "notes": [{"kind": "library", "text": "fs4, a small Rust crate, on every OS"}],
 "qa": [{"q": "What about summaries?", "a": "The open tab is copied."}],
 "replies": ["⌨️ Without the shortcut", "📄 Copy the summary too"],
 "ask": {"q": "Keep the shortcut?", "options": ["Yes", "No"]},
 "tested": [{"on": "Unit tests", "ok": true}, {"on": "Windows", "ok": false}]}
```

- **why**: the reason in a few plain words that stand on their own (no "because"). It is shown in handwriting
  under the title. `impact` holds the evidence and appears only in the opened details.
- **visual** `app`: the real frontend of both versions with Tauri mocked, live and clickable. `steps`:
  `click T`, `type T << text`, `key Meta+f`, `wait 500`, where T is `text=…`, `label=…` (an icon's name) or a CSS selector.
  Also `beforeSteps`, `afterSteps`, `lang` ("he-IL"), `settings` (keys of app_config.json), `storage`
  (localStorage, including the mock's `mock-*` knobs), `fake` (`{"transcribe": {"reject": {…}}}`: what a command answers), `size`, `focus: "full"`, `only: "after"`.
  `flow`: `before` and `after` are lists of short steps; `!` marks a bad one, `+` a good one.
  `text`: `before` and `after` are strings; `[[…]]` highlights.
- Anything visible uses `app`. Use `flow` when nothing on screen changes.
- **verdict** and **decisions** come from the critic, worst first: what was chosen, instead of what, at what
  cost. A click opens those lines as a diff. `put` refuses `ready` without them.
- The server adds what the diff itself says (new libraries, permissions, settings, `unsafe`, addresses, size),
  so a card cannot leave it out.
- **replies** are answers the maintainer is likely to want on this very card, in their words, as buttons: up to 4,
  44 characters each, with an emoji. Never generic ones ("Explain", "What are the risks?"): leave them out instead.
- **notes** are what the maintainer would be angry to learn later: `library` (new dependency or shipped
  binary, on which OS), `data` (user data, telemetry), `deploy` (live on merge), `risk`.
  None? Leave it out.
- **qa**: the questions they would ask before merging, answered. **ask**: only a choice that is theirs.
- **tested** is honest: say what was not run.
- `put` refuses text that is too long. Cut it; do not move it to chat.
- A PR built on another one waits for it: Merge stays off until then. When GitHub shows `main` as its base
  anyway, name the other branch in `"on"`.
- Work in progress gets a card with only `id` and `title`.
- When a PR changes after a comment: `put` it again with `"changed": "what is different now"` and
  `"status": "ready"`. It comes back first in line, and `changed` is your answer in the chat of the card. Always
  close the loop: a comment never ends without `changed` or a `--say` answer.

## Ideas

Things nobody started yet, for the maintainer to pick. `"status": "idea"`, `id` is the branch it would get,
`visual` shows today against how it would be, and it needs `minutes` (your own working time) and
`"plan": [{"what": "the concrete step or choice", "cost": "its price or risk"}]`, from someone who read the
code it touches. `refs` are issue numbers. `verdict` is your recommendation, also when that is not to build it.
The click sends `start`; when its PR opens, the same card becomes its review.

## The critic

Start subagents that did not write the PRs, several PRs each, in parallel, with [critic.md](critic.md) as the
brief. Copy `verdict` and `decisions` to the card unchanged: never soften them. Send `bugs` to the PR's author.
On `stop`, fix first and have it judged again; the maintainer should not spend a look on it. After any later
push the card says that the code changed since it was judged, so judge again what changed.

Run `check.py` and look at the screenshots before a card becomes `ready`.

## Clicks

`wait` prints one JSON line per click and exits, which wakes the session. Act, then start `wait` again at
once. Clicks made meanwhile are kept.

- `merge`: the user approved that PR at that commit, and nothing else.
  `gh pr merge <pr> --squash --delete-branch --match-head-commit <sha>`. An approval is given once: on a
  conflict or a failed check, fix it, run the checks and merge, and say what was done on the card. Ask again only
  when what the user gets changed beyond the card. Approval never covers a release.
  `set` and `put` leave a card approved while its click waits for you; a comment written before you got the click takes it back.
- During a round, merge fixes of tests, the build or development tools without a card, and say so in the talk. Anything a
  user of the app could notice, and any new dependency or permission, still gets a card.
- `merge` with `when_ready`: approved ahead of its turn. Finish what it waits for (the PR below it, a conflict,
  a fix), then merge it without asking again, unless the behaviour changed beyond the card.
  An event with `after` is stacked: never merge it before that branch is in.
  Cards with nothing to decide can be approved together; each still arrives as its own `merge`.
  Solve a conflict once, right before the merge, not every time main moves.
- Any message can carry `image`, the path of a screenshot the user pasted: read it.
- When an agent starts on a card: `set ID working --minutes 12` (or `fixing`), your honest guess. The top of the page shows
  how many work, how far the round is and when the last one should finish, corrected by how long earlier ones took.
  Cards that wait for something else get no minutes.
- When an answer leaves a choice, offer it: `set ID ready --say "…" --options "👍 Merge" "🔍 Check again"`. A click
  comes back as a `comment` with that text; one that says to merge is a merge.
- `chat` and `reply`: the talk about the whole round. Answer with `board.py say "…"`.
- `check`: one more review by a subagent that neither wrote nor judged the PR. It fixes what it finds and
  pushes; then merge what came out and say in the chat what was fixed. If it is not safe, or the behaviour
  changed beyond the card, put it back as `ready` with the reason instead.
- `comment`: a question gets `set ID ready --say "answer"` (up to 400 characters, kept in the card's chat). A change goes to the agent that wrote the PR;
  the card shows as being worked on until you `put` it again. A comment that plainly says to merge is a `merge`
  at the `sha` in the event; "fix this and merge" approves the result of that fix.
- `start`: build that idea, as planned, in its own branch and PR. It approves the work, not the merge.
- `answer`: the choice for `ask`. Apply it.

The user works on the same computer while the agents do. Tell every agent to start builds, tests and linters with
`.claude/skills/review/heavy.py CMD…`, and anything that runs a speech model with `heavy.py --gpu CMD…`: they take turns,
so the computer stays cool and timings are true. Speed comes from agents thinking in parallel, not from parallel builds.
Nothing may pop up on their screen either: no debugger attached to a process, and nothing else that makes the system ask
for a password or a permission. What needs one is listed as not checked. A test window stays small, plain and behind
everything else, for seconds.

The user looks at the board, not at the session. Ask every question that matters there, with the answers as
buttons: `board.py ask "Split transcribe.rs?" "Split at the end" "Leave it" --why "It passed 700 lines"`. Your advice is
the first answer. It stays above the cards, one question at a time, until it is answered, and the answer is kept in the
talk; it comes as a `reply` with the `question`, in their own words if they typed it. Answers
offered on a card are listed there too. When something settles a question elsewhere: `board.py answered "transcribe.rs"`.
`board.py show` ends with what is open. `say` is for notes only.

Only the user clicks. Never post to the board's API or mark a card approved yourself. To try the board out,
use `--dir <scratch>` and another `--port`.

Everything the board remembers (cards, chats, clicks, builds) is in `data/` next to this file. It never goes to git.
