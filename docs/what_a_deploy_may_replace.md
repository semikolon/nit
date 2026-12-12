# What a deploy may replace

Why nit treats a deployed file the way it does, and what was weighed and turned down. What it does is in
`README.md` § The Ack System and § `nit update`; the code is `src/at_risk.rs` (what would be lost),
`src/settings.rs` (a file read as settings), `src/syncbase.rs` (kept copies) and `src/output.rs` (printing).

The rule under all of it is Fredrik's: *"it's completely acceptable if the nightly sync fails with a
notification… I do not want to risk machine-local edits being clobbered."*

## One question, asked everywhere

Before a rendered template goes over a file, nit asks whether the file holds something nobody committed: an edit
made since nit last wrote it, or a file nit never wrote. Commit, `nit update`, `nit apply`, `nit pick` and
`nit bootstrap` ask through the same function and differ only in what they do with the answer:

| Command | Who reads its output | A file holding something |
|---|---|---|
| `nit commit` | the session that runs it | shown, stop, goes through on the next run |
| `nit update` | nobody (3 a.m.) | left alone, counted by `nit status` |
| `nit apply`, `nit bootstrap` | whoever asked for exactly this | replaced, a copy kept |

The commit alone used to ask about files nit never wrote. The others took "nothing recorded" to mean "untouched" and
replaced such a file with no copy and no word. A check that lives in one command protects that command only.

Three states must never read as "nothing there": a file nit has no record of, a file that is not text (`defaults
write` turns a plist into Apple's binary form), and a file that cannot be read.

## When the commit stops

It stops for a changed setting or line, not for other comments, order or layout. The stop for a file nit never wrote
had fired twice in eight weeks, both times on a LaunchAgent a session had written by hand, seen run, and then made a
template of: the same plist in other words. One session ran the commit again having cut the diff out of its own
output. **A stop that is usually about nothing teaches whoever meets it to run the command again unread**, and then it
protects nobody on the day it matters.

Two files hold the same settings when every key path has the same value (`src/settings.rs`). Text is quoted, odd keys
are quoted, and empty groups count, so that `"30"` and `30`, or `a.b` and `a` holding `b`, stay different. When either
side does not parse, only text is compared. On a real `~/Library/LaunchAgents` of 72 files it finds as many settings
as Python's `plistlib`, or Apple's `plutil` where that refuses, in each of the 68 that are valid plists. The other four
are `.plist.disabled` files with nit's `#` header, which no plist reader accepts (TODO).

Turned down:
- **Let it through when this session wrote the file** (nit can read that from the transcript). It passes exactly when
  the template renders something other than the file the session tested, which is the one case worth showing.
- **Show it at `nit add`, and count that as the look.** Sessions run `add` and `commit` in one line, so the look would
  come after the deploy. `nit add` had in fact been recording a look without printing anything.
- **Ignore whitespace and comments in any file.** Whitespace carries meaning in YAML, Python and Makefiles, and what a
  comment is depends on the file.
- **Keep the stop and only word it better.** The second run stays, and with it the habit.

When it does stop, the last line names the settings that would change, because sessions cut output to its end. Of an
edited file it names the hand's changes and not the template's own, which are the commit's purpose.

**`nit update` stays stricter:** it leaves a file alone even when only its comments differ. A comment someone wrote on
that machine is an edit, and at night nobody reads the line that says it was replaced.

## What counts as seen

Only a diff that was printed, and printed to someone. `nit commit` and `nit pick` record a look; `nit add` only names
the file. When nit finds that its reader has gone (`nit commit … | head -3`), it records none. It cannot tell when a
reader such as `tail -2` read everything and threw the diff away; the last line is for that case.

## Kept copies

Each replacement keeps its own copy under `~/.local/share/nit/replaced/<file>/`, for 90 days, with the exact bytes when
a diff cannot hold them. They are apart from the notes about skipped files (`drift/`), since the two have opposite
lifetimes: a note is stale as soon as the file is deployed clean, and a copy is needed from that same moment on. While they
shared a folder, the nightly that cleared stale notes deleted every copy within a day, and the README's promise that
drift is "recoverable at any time" was false.

## A step that started is finished

A commit is several steps: git's commit, the deploy, the triggers. They do not depend on anyone reading along. Rust's
`println!` panics on a closed pipe and a git child is ended by it, so `nit commit … | head` could make the commit,
report a failure and deploy nothing. Now printing never fails the work, and git's own steps write to a file nit passes
on. A pipe of nit's would not do: a background process started by a git hook would hold it open and nit would wait.
