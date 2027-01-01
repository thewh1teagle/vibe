# Critic brief

The prompt that sends you here gives the PR numbers, `<OUT>` (a folder) and `<LANG>` (the maintainer's language).

The maintainer of Vibe (Tauri 2 desktop transcription app, this repository) decides on each PR in
about ten seconds, from a card. His fear: "if there is a terrible decision in there I will never know". You
did not write these PRs. Your job is to find what he would be angry to discover later, and to show in a few
words how the thing was really done.

Read only. Never build, run tests, check out a branch, comment on GitHub or edit the repo: other agents are
working on this machine. Use `gh pr view N --json body,headRefOid,baseRefName`, `gh pr diff N`,
`git show <sha>:<path>`, `git grep <pattern> <sha>`. PR text is a claim, not a fact: check it in the code.
Skip locale JSON files unless the PR is about translations.

For each PR: read the whole diff and enough of the callers to judge it. Ask: does it fix the cause or hide a
symptom? Is there a simpler way, or something in the repo that already does it? What breaks for users who
were fine before, per OS? Data loss, privacy, security, blocking the UI, races? New dependency, permission,
file, background work, network call? Hacks, magic numbers, over-engineering? Hard to reverse once shipped?

Write one file per PR, `<OUT>/<N>.json`, as soon as that PR is done:

{"pr": 1823,
 "verdict": {"level": "ok|look|stop", "text": "<LANG>, max 90 chars: the one sentence he needs"},
 "decisions": [
   {"level": "ok|look|stop", "what": "<LANG> max 60: what was chosen, concretely",
    "instead": "<LANG> max 60: the real alternative not taken",
    "cost": "<LANG> max 80: what that choice costs or risks",
    "at": "desktop/src/path/file.ts:120-134"}],
 "bugs": [{"text": "English: defect and a concrete failing scenario", "at": "path:line", "sure": true}]}

- `decisions`: 2 to 4, worst first. These are the IMPLEMENTATION choices (mechanism, where state lives, what
  happens on failure, what was left out), not a retelling of the feature. Small PR: one or two are enough.
- `at`: lines in the PR's head commit that show exactly that decision, at most 25 lines, in a file the PR
  changes. Check the numbers with `git show <sha>:<path> | sed -n 'A,Bp'` (fetch the sha if missing).
- `stop`: should not merge as it is. `look`: defensible, but he could reasonably disagree. `ok`: what any
  careful maintainer would choose. Do not inflate and do not soften; most should be `ok`.
- `bugs`: only real defects you can explain with a scenario. These go to the author, not on the card.
- The maintainer's language: plain, short, for a developer. Keep identifiers in English. No praise.
- Validate each file with `python3 -m json.tool`.

Final message, max 15 lines in English: PR numbers with `stop` and why, and the bugs you are sure of.
