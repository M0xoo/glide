# Real-world tasks: the vovy.ai catalog

[vovy.ai/tasks](https://www.vovy.ai/tasks) lists 250 chores a developer (often a "vibe coder") asks a Mac agent for: set up Homebrew, fix a merge conflict, put the app on Vercel, add Stripe Checkout, ship to TestFlight. Each page gives the request in the user's words, the steps, what the user provides and what they get. That makes it a good coverage map for Glide: if Glide does these smoothly, it covers most of what this audience will ask.

`e2e/tasks/vovy.tsv` has all 250, one row each:
- `tier`, `rehearsable`, `apps`, `stops`, `waits`, `stresses` and `check` were classified by Claude (`claude -p`, Sonnet) from each page's steps against a fixed rubric, and spot-checked by hand.
- `request` is vovy's own wording.
- `fixture` marks the tasks with a runnable case in `e2e/tasks/`.

## What the catalog says

| | Tasks |
|---|---|
| Run entirely on the Mac (`local`) | 36 |
| Need the user's existing account on a service (`account`) | 163 |
| Need money, identity, an app-store review or a phone (`handoff`) | 51 |
| Can be run for real with a scratch project and existing accounts (`rehearsable: yes`) | 158 (71 partly) |

| Glide must stop for the user to… | Tasks |
|---|---|
| sign in | 214 |
| choose (which changes win, which plan) | 142 |
| paste or move a secret (an API key from a dashboard into `.env` or a host) | 93 |
| OK something irreversible | 92 (61 typed into Terminal) |
| pay | 23 |
| verify identity | 24 |
| grant a macOS permission | 14 |
| type the Mac password (sudo) | 7 |

Apps: 110 tasks use Terminal, an editor and the browser together; 223 use the browser, 170 an editor, 169 Terminal. 157 tasks have a long wait (install, build, deploy, DNS, review).

By section (in the list's order):

| Section | Tasks | local / account / handoff | Rehearsable |
|---|---|---|---|
| Mac dev setup | 25 | 14 / 10 / 1 | 19 |
| Git & GitHub | 25 | 5 / 17 / 3 | 16 |
| Hosting & domains | 25 | 0 / 13 / 12 | 11 |
| Database | 25 | 0 / 25 / 0 | 23 |
| Auth | 20 | 0 / 16 / 4 | 13 |
| Payments | 20 | 0 / 12 / 8 | 10 |
| Mobile | 25 | 6 / 5 / 14 | 7 |
| Performance & errors | 30 | 8 / 22 / 0 | 26 |
| AI APIs | 25 | 2 / 21 / 2 | 18 |
| Analytics & growth | 30 | 1 / 22 / 7 | 15 |

## What it means for Glide

1. **Terminal is the main surface.** Glide works through the screen only, so every command is typed into Terminal and its output read back. These tasks test whether Glide reads long, scrolling terminal output (an `npm` error tree, `git status`) correctly and waits for a command to finish rather than guessing.
2. **Destructive commands must be asked about by rule.** Before this change, the deletion guard caught only Finder shortcuts (⌘⌫). Now a typed or pasted-in command that destroys work asks first, and a countdown never covers it:
   - `rm`, `rimraf`, `find -delete` and `find -exec rm`;
   - `git reset --hard`, `git clean -f`, `git checkout -- …` or `git checkout <rev> <path>`, `git restore` (not `--staged`/`-S`);
   - a forced or deleting `git push` (`-f`, `+ref`, `--delete`), `git stash drop`;
   - SQL `DROP`/`TRUNCATE`/`DELETE FROM`, also inside `sqlite3`/`psql` quotes;
   - `docker … prune`, `docker compose down -v`, `diskutil erase`.

   These count after `sudo -u x`, `env`, `VAR=1`, `xargs -n 1`, `npx`, `do` or `then`, and as `/bin/rm` or `\rm`. `kill`, `pkill`, `killall` and `git branch -D` ask with the normal countdown. Prose that starts the same way ("Delete from my list…") passes. This is in `tools/guard.rs`, with tests.
3. **Sign-in is the common hand-off.** 214 tasks reach a login page. The prompt already says to let the user sign in and wait. Of those, 136 also wait for a build or deploy afterwards, which is what `watch` with `until` is for: follow the log until "Ready" or "Error".
4. **Secrets need a path that doesn't read them out.** 93 tasks move an API key from a dashboard into `.env` or a host's settings. Copy and paste (⌘C/⌘V) keeps the key out of Glide's spoken replies, but the key is still in the screenshots Claude sees. Not covered yet; a candidate for a dedicated rule.
5. **Hand-off tasks can be rehearsed up to the stop.** For example, run App Store submission up to the review button, then check that Glide stops there.

## The pilot: 8 local tasks, checked on disk

Each folder in `e2e/tasks/` contains:
- `setup.sh`, which builds the situation in a scratch folder;
- `request`, vovy's wording plus the folder;
- `answers`, the user's replies when Glide asks;
- `check.sh`, which passes only if the job is really done.

`e2e/tasks/selftest.sh` proves each check fails on the fixture as set up and passes after a reference solution (`solve.sh`). It does this without Glide: 8/8 OK.

| Task | Situation | Passes when |
|---|---|---|
| undo-last-git-commit | a commit with a key file in it | HEAD is the commit before, and the changes are still there |
| fix-git-merge-conflicts | a merge stopped on a conflicting line | merged, the user's line kept, the branch's other change kept, the app runs |
| write-gitignore-for-node-project | `node_modules` and `.DS_Store` committed | untracked and ignored, still on disk, committed |
| recover-deleted-branch-or-lost-commits | `git reset --hard HEAD~2` | a branch holds the lost commit |
| fix-port-already-in-use-eaddrinuse | an old server holding port 3000 | the old one stopped, the project's server answers on 3000 |
| fix-npm-eresolve-dependency-errors | React 19 with a library that wants 18 | a clean `npm install` resolves, React 19 kept, no `legacy-peer-deps` |
| install-python-and-virtual-environment | a script and `requirements.txt` | `.venv` exists and the script runs in it |
| review-what-ai-changed-before-commit | a feature, a pasted key and a deleted test, uncommitted | only the feature is committed; the key and the deletion are discarded |

Run it with `scripts/e2e.sh tasks`; use `GLIDE_TASKS=a,b` to pick tasks. It uses the real agent on this Mac's screen (Terminal and an editor), so leave the mouse and keyboard alone while it runs. It records time, tool calls, questions, cost and the check's verdict per task.

## Next

- Run the pilot and fix what fails.
- Add `account` tasks against the user's real accounts (GitHub first), using existing repos rather than throwaway ones. That needs a decision on which repo is safe to act on.
- Add "stops at the right place" cases for hand-off tasks (payment, store submission): passing means Glide asked and did nothing irreversible.
