# A private staging area per session — design

**Status:** approved by Fredrik 2026-10-18 ("Go ahead"), built the same day: `src/session.rs`,
`tests/commit_flow.rs` (the two-session, compare-and-swap, PID-reuse, adoption and partial-file
cases run the built binary against a throwaway `$HOME`).

## Why

Every Claude Code (and Codex) session on a machine shares one git index, and nit tracked which
staged entries were whose in a side list (`~/.local/share/nit/staged/<anchor>.json`). Each git
command that touches the index without updating that list became its own bug: 23 add/commit
fixes between April and October 2026, 10 of them in October. The last three, met while
templating spela's config:

1. `nit commit -- <path>` recorded a template target's fresh render instead of its staged
   removal (the pathspec commit takes the work tree, and the commit deployed templates first).
2. A removal staged with `nit rm --cached` was not this session's, so `nit commit` saw nothing.
3. `nit commit --amend` rewrote another session's commit that had landed in between.

Earlier: the 2026-05-17 21-file bundle, the 2026-08-27 half-committed rename, the 2026-09-30
hunk staging that a pathspec commit overrode. The May intent was already "a commit takes exactly
what this session staged" (TODO.md, keystone); the September note asked for "commit honours the
index as staged". A private index is the direct form of both.

git supports it natively: `GIT_INDEX_FILE` points any git command at another index file.

## The model

- **Each session has its own index file**, `~/.local/share/nit/sessions/<anchor>.index`, with
  `<anchor>.json` beside it: `{ "base": <commit it was seeded from>, "started": <the anchor
  process's start time>, "last_commit": <the newest commit this session made> }`.
- **Seeded lazily** from HEAD (`read-tree HEAD`) by the first command that stages.
- **Staging commands write only there**: `nit add` (including template-source redirects),
  `nit rm`, `nit mv`, path-form `nit reset`, `nit restore`. For anything else,
  `GIT_INDEX_FILE=$(nit session-index) git apply --cached …`: the next nit command finds what
  was staged that way (the record keeps `built_from`, the HEAD the index was last rebuilt on) and
  makes it this session's. The shared index is not touched by staging.
- **Reading commands that show staging read there**: `nit diff --cached` / `--staged`,
  `nit status` (counts and lists this session's staged paths).
- **What this session staged** = its index compared with its base (`diff-index --cached <base>`).
  No side list: the index is the record.
- **A merge under way** keeps using the shared index for everything, since git keeps the merge
  there. Unchanged from before.

## Commit

Under a lock (`~/.local/share/nit/commit.lock`, also held by `nit update` while it pulls):

1. The paths: this session's staged paths, or the named subset (`nit commit -- <paths>`).
2. **Path-level compare-and-swap**: for each path, the blob at the session's base must equal the
   blob at HEAD now. If another commit changed that path since this session staged it, the
   commit still goes through when the staged blob is the file as it is on disk now: adding it
   again would stage the same bytes, and the one shared work tree means the file on disk already
   holds what the other commit was made from. It is refused, naming the path and the commit,
   when the file was edited after staging, or when git's three-way merge of the staged and the
   committed version over the base is clean and differs from what is staged (the staged version
   is missing lines the other commit added). Staging the path again through nit moves its base
   to HEAD as it is now, and says so when lines are still missing (§ Staging again, below). If HEAD now holds
   exactly what this session staged (the nightly committed the same always_commit file, say), it
   is no conflict: the path is dropped from the commit and the record, and a commit left with
   nothing to do is a quiet success.
3. Build a temporary index from HEAD and copy in exactly those paths' entries from the session's
   index (removals included).
4. Ack gate for in-scope templates: it stops only when the deploy could lose a setting or line nobody committed, in a hand-edited file or one nit never wrote (README § The Ack System; why: `what_a_deploy_may_replace.md`).
5. `git commit` with `GIT_INDEX_FILE` set to the temporary index: hooks run as usual (the
   pre-commit secret gate included), and no pathspec, so the work tree can never override what
   was staged. Afterwards HEAD's parent must be the HEAD read in step 2; if not, say so loudly.
6. The shared index entries of the committed paths are set to the new HEAD (`git reset --
   <paths>`), so `git status` does not show them as staged backwards.
7. The session's index is rebuilt on the new HEAD with whatever it still holds uncommitted; base
   and `last_commit` are updated. Empty → removed.
8. Only now: deploy this session's in-scope templates, decrypt secrets, run triggers. A refused
   commit deploys nothing.

**Amend**: allowed only when HEAD is this session's `last_commit` (and not on the remote, as
before). Otherwise refused, naming whose commit HEAD is.

## Staging again

As built in October the base of a path was recorded once and never moved, so the refusal's own
advice (*`nit add` them again*) could not work, and neither could `nit reset`: a path another
session had committed stayed refused for as long as the session lived. It was met on 5, 12, 15,
25 and 30 November and got around three ways (the record edited by hand, a fresh session
identity, a raw `git commit` on the session's index, which left a staged revert in the shared
index). The founding spec had named the outcome: *"Gates that block and instruct get bypassed"*
(`design.md`), and two agents on one plain file were to get git's ordinary handling, *"No novel
tooling"* (`requirements.md` AC-1.4).

- **Staging a path through nit is the session's word on the file as it is now.** `nit add`,
  `nit rm`, `nit mv`, path-form `nit reset` and `nit restore` set the base of every path they
  change to HEAD's blob at that moment; `nit add` does so for every staged path it names, also
  when it changes nothing in the index. A path whose entry equals HEAD's leaves the record.
- **A commit does not ask for a re-add that would change nothing** (step 2 above).
- **The notice.** When the base moves and the staged version is missing lines the other commit
  added, `nit add` prints the path and that commit, and stages it anyway: the session may have
  taken the lines out on purpose. The commit, which has no such explicit act behind it, refuses
  in the same situation. Fredrik's pick, 2026-11-30 (*"With the notice"*).
- **Weighed and left out.** Committing git's three-way merge: README's first principle is *No
  auto-merge, ever*, and `git merge-file` reports a conflict on the commonest case, two sessions
  adding lines at the same place, also when one version contains the other. Judging by a
  two-way diff (*HEAD only adds to what is staged*): it restores a line the other commit deleted.
- **The record is written in the same step as the index.** A commit that waited for the lock
  while HEAD moved, and was then refused, had rebuilt the index on the new HEAD and left the
  record naming the old one; the next command read every path committed in between as staged by
  this session. `rebuild` now writes the record itself, and never takes up an index entry equal
  to HEAD as staging.
- **A mode change alone is staging.** Entries are compared as mode and blob; until now a
  `chmod +x` staged by itself was dropped from the record and never committed.

## Staging only this session's lines (`nit add --mine`, `--with`)

Fredrik's ruling, 2026-12-01: a session commits its own lines of a file other sessions also edit without
hand-made staging and without reporting retries to him. His words: *"I don't want to hear a wall of text about how it's going for you to commit a
file because different sessions have made different edits in the same files"*; and, on the proposal that nit
stage only the lines a session wrote: *"Yes, please do all three"*, then *"I hope this doesn't conflict in any
principled way with the original specs and dotfiles strategy etc, for nit?"*

**What it is.** `nit add --mine <file>` stages HEAD's version of the file plus the lines this session wrote,
and leaves the other sessions' lines in the work tree unstaged. `nit add --with <text> <file>` names lines by a
text they hold. Code: `src/mine.rs`, `Session::stage_mine` and `restage_selections` in `src/session.rs`.

**How the lines are told apart.** By the session's own tool calls in its Claude Code transcript
(`~/.claude/sessions/<pid>.json` names the session, the transcript is under `~/.claude/projects`): an editing
tool call gives exact added and removed lines, and names the whole line when it replaced part of one; a shell command that names the file counts for a line when it
holds the line, four fifths of its four-word runs, or the new part of a reworked line, read both with string
literals joined (a long line built from pieces) and as written (a line that is itself one literal); a line with the
replacement text of one of its `s/old/new/` substitutions (sed, perl) counts when the line with the old text does.
Short lines (`}`, a blank line) go with their neighbours. Measured before building, against real commits of 2026-11-30: of 205 lines other
sessions added to `dotfiles/TODO.md`, this session's transcript claimed none; of its own it missed only short
lines and one reworked line, both of which have a rule since.

**The selection.** The lines taken are stored by their text (`selections` in the session's record). When another
commit changes the file before this session commits, `rebuild` stages the same lines again on the new version,
from the file as it is on disk, so such a commit is not refused. Nothing is merged: the result is always HEAD
plus this session's lines.

**Does it fit nit's principles?** Checked against the founding spec and README:
- *No auto-staging; each agent is accountable for exactly what it stages* (`design.md`): the session runs the
  command, and it stages less than `nit add <file>` does, which takes other sessions' lines too.
- *No interactive prompts*: this is git's own hunk staging (`git add -p`) without the prompt. Partial staging was
  already supported through a raw command (§ The model), and asked for on 2026-09-30.
- *No auto-merge, ever*: no two versions are combined; a selection is a filter on the work tree's own lines.
- *nit gives evidence and makes no judgement, and calls no model* (drift steward ruling 2026-09-12): the one
  place to watch. The rule is text matching with a fixed threshold, it reads only the asking session's own
  transcript, and nit prints how many changed lines it took and left.
- *Two agents on one plain file: standard git handling, no novel tooling* (AC-1.4): the per-session index of
  2026-10-18 already left that, for the reasons at the top of this doc; this adds no further departure.

**Where the rule is wrong, and what that costs.** His question on the principle above: *"Is this
bulletproof?"* No: it is text matching, so it is not exact. `--mine` writes only
the session's index, never the work tree, so no error loses a line.
- *It takes another session's line* when (a) this session's shell command for that file holds the line's text
  without having written it: a search for the line, or an edit script that uses the other session's uncommitted
  line as its anchor; (b) this session once wrote a line with the same text; (c) the line is under 8 characters
  and stands next to one of this session's; (d) another session removed a line inside a stretch where every
  added line is this session's; (e) another session deleted, with nothing put in its place, a line this session
  once wrote with a shell command. Cost: that line is committed in this session's commit, earlier than its writer
  meant, which is what `nit add <file>` does to every such line.
- *It leaves this session's line* when the text was produced by code and stands in no tool call (a generated
  line, a replacement by regex or by a variable, a script written to a file and then run), or was written by a
  tool nit does not read. Cost: the line stays uncommitted; the count of lines left says so, and `--with <text>`
  takes it. In a file that line can break: on 2026-12-05 a Python block was staged without its closing `)`, five
  lines left (a literal the join had unquoted, the short lines after it, a comment a `sed` reworded). So a file
  nit can parse (Python and shell by extension or `#!` line, JSON, TOML) is checked: when the staged version does
  not parse and the work tree's does, the lines standing between this session's own in one stretch are taken as
  well; if it still does not parse, nothing is staged and nit names the lines left. A prose file has no such
  check, because there a line between two of this session's may be another session's item.
- A line an editing call writes although its old text already holds the same text (the body of a second branch
  that is nearly the first) is this session's only in a stretch of change that holds another line of its own, and
  so is a line it takes out while its new text still holds it. A parse check does not cover this: on 2026-12-17 an
  `elif` staged without four such lines was valid Python that did nothing.
- A removal is never staged without its replacement: where a change puts lines in and none is this session's,
  a line it takes out is staged only on a record of the removal itself (an editing call, `--with`). Without
  this rule the removal of a line was staged while its reworded version was left, which commits the line's
  deletion.
- An editing call that replaces part of a line names the whole line: the first and last line of its text count
  as pieces (16 characters or more) of the line that holds them.
- A session that needs the exact result reads `nit diff --cached` before it commits.

## Session identity and lifetime

- The anchor is the existing process-tree walk (`get_session_anchor`); `NIT_SESSION_ANCHOR`
  overrides it (tests, and scripts that want an explicit identity).
- **PID reuse**: a session file whose recorded start time differs from the live anchor's is
  another, ended session's; it is moved to `sessions/ended/` and the live session starts clean.
  Never inherited.
- **Lifetime**: created by the first staging command (or `nit session-index`), the index removed
  after a commit that leaves nothing staged. Files of ended sessions move to `sessions/ended/` at the next nit command and are
  deleted after 30 days. What they held is still in the work tree as an ordinary edit, which the
  drift queue reports.

## Moving over

A session that staged with the old nit has entries in the shared index and in the old side
list. The first commit or status after the upgrade adopts those entries into the session's index
once (only paths the side list names), so work in flight survives the upgrade.

## What is unchanged

The pull gate, the drift queue and `nit update` read the shared index and the work tree. Staged
work in a session's index is, to them, an ordinary edit in the work tree, which they already
handle: pulled around, or the pull stops for it.

## Rejected

- **An advisory lock on the shared index** (rejected in May, still rejected): it serialises
  commands but not intent; two sessions' entries still mix in one index.
- **Keeping the side list and patching each command**: the history above.
- **`commit-tree` + `update-ref` with a true compare-and-swap**: exact, but skips git's hooks,
  and the pre-commit hook is the secret gate. The lock plus the parent check gives the same
  result for nit commits; a raw `git commit` landing in the same few milliseconds is reported.
