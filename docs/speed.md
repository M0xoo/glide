# Speed: measurements and decisions

How long Glide takes was measured on a real Mac with `GLIDE_TRACE` traces of the e2e suites
(`scripts/e2e.sh agent`, `scripts/e2e.sh app`), split into the model's thinking and Glide's own
tool time. Re-run them after any change to the action or voice path.

## Where the time went

On a typical step the model (Sonnet, effort low, prompt cache warm) takes 1.2–1.5 s to answer.
Before this round, Glide's own time on the same steps came from three things:

- **Fixed waits.** 600 ms after every batch before looking again, and the model's own
  `wait` actions (15.3 s across the 7 agent tasks), used whatever the screen did.
- **The keyboard stuck on Glide's panel.** After a typed request, hiding and showing the panel to
  let go of the keyboard was coalesced into nothing, so the first keys went into Glide's own field
  and the model spent steps finding out why.
- **Round trips for nothing.** A `{"do": "screenshot"}` inside a batch was refused as an unknown
  action, costing a whole model turn (~1.3 s).

## What changed

- **Wait for the screen, not the clock** (`glide_desktop::settle`, as Playwright's auto-waiting
  does). A cheap summary of what's in front (front app, window count, the focused window's
  title, children, sheets and frame, the focused element and its text length) is read every
  25 ms. A step is over once it holds still:
  - after a batch, 100 ms still, at most 600 ms;
  - after typing, before the next key, 150 ms still, at most 800 ms. A Return pressed before
    Finder's Go to Folder had taken a typed path did nothing, and cost 3 model turns;
  - a `wait` of 1 s or less ends after 200 ms still. A longer one is for something to load: it
    ends early only once the screen changed and then held still.
- **`open_app` returns once the app is in front** (by its display or bundle name, or any newly
  focused app), or at once for a menu-bar app, instead of the model adding a wait.
- **Keys leave the panel for real.** The panel hides, then shows again only once hidden, and if
  Glide still has the keyboard, it hands activation to the app the user was in.
- **A look at the screen in a batch** comes back after the batch instead of failing it.
- **The click preview** (Balanced pace) is 60 ms, down from 160 ms.

## Voice: the agent starts while the user finishes

- **Early send** (LiveKit Agents' "preemptive generation"). Hands-free, a finished sentence
  ("Open Safari.") goes to the agent as soon as the recognizer settles it, instead of after the
  ~1.1 s pause that ends the turn. The agent can't act on it before the turn ends: screen actions
  wait while the user talks. Words said after it go to the agent as an addition, and an action
  planned without them is held and re-planned.
- **Settle at a pause.** After 300 ms of silence, the recognizer is asked to finalize the words so
  far (`SpeechAnalyzer.finalize(through: nil)`), so they settle while the turn is still open
  instead of after it closes.

## Results

Agent suite, the same 6 tasks, total time from request to done:

| task | before | after | steps |
|---|---|---|---|
| TextEdit note | 3.9 s | 3.0 s | 1 → 1 |
| Calculator sum | 11.9 s | 6.5 s | 3 → 2 |
| correction mid-task | 5.2 s | 3.9 s | 3 → 2 |
| Finder folder | 14.3 s | 9.3 s | 5 → 5 |
| takeover and continue | 17.9 s | 12.8 s | 5 → 4 |
| ask before trashing | 1.7 s | 4.9 s | 1 → 2 (the model took the Go to Folder path) |

Glide's own tool time on the Calculator task went from 5.8 s to 2.4 s. The model's thinking time
is now most of every task.

Voice, end of speech → request at the agent (`scripts/e2e.sh app`):

| case | before | after |
|---|---|---|
| request, TV talking before it | 0.90 s | 0.07 s |
| request, TV talking on after it | 1.54 s | 0.10 s |
| request, TV under it | 0.61–0.90 s | 0.10 s |
| request over a video playing on the Mac | 1.13 s | 0.05 s |
| request with a pause mid-sentence ("Open Safari. … and search…") | n/a | 0.83 s, sent as 2 messages |

Word error rate 0 in all of them.

## Tried and not kept

- **Haiku instead of Sonnet.** All 6 tasks passed, about 10× cheaper, but not faster: some
  first answers took about 5 s, and it took more steps.
