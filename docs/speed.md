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
- **The click preview** (Balanced pace) is 25 ms, down from 160 ms then 60 ms. The pointer's
  glide shows where it goes and the ring stays up after the click; at 60 ms, nine Calculator
  keys spent half a second in the beat alone. The click no longer waits 30 ms after its last
  mouse-up either (only between the clicks of a double click). Real-Mac cost per click was about
  120 ms; this takes roughly 65 ms of it. Still to measure on the Mac.
- **One character per key event, outside text fields.** Typed text went out 16 characters per
  event: a text field takes all of them, but Calculator kept only the first, so "4827*39=" came
  out as "4" and the model spent a second step clicking nine buttons (6.5 s for the task, 2
  steps). When the focused element has no text selection (`AXSelectedTextRange`), each
  character now has its own event; a text field still gets 16-unit events, so a slow one keeps
  up with long text. A whole emoji or accented letter is never split.
- **Keys right after a click** still wait 30 ms: a click on another app's window brings it
  forward only once that app takes the mouse-down.

## Voice: the agent starts while the user finishes (removed)

Both of these were taken out after real use (2026-12-19). Finalizing at every 300 ms pause made
the recognizer commit words without hearing what came next ("Rumo" for "remove", "Chronodan" for
"Chrome") and end them with a full stop, so a pause mid-thought read as a finished sentence: the
turn ended after the short sentence wait, and the half thought went to the agent on its own.
A turn now goes to the agent once, when it ends, as in 0.5.0.

- **Early send** (LiveKit Agents' "preemptive generation"). Hands-free, a finished sentence
  ("Open Safari.") goes to the agent as soon as the recognizer settles it, instead of after the
  ~1.1 s pause that ends the turn. The agent can't act on it before the turn ends: screen actions
  wait while the user talks. Words said after it go to the agent as an addition, and an action
  planned without them is held and re-planned.
- **Settle at a pause.** After 300 ms of silence, the recognizer is asked to finalize the words so
  far (`SpeechAnalyzer.finalize(through: nil)`), so they settle while the turn is still open
  instead of after it closes.

Its successor, which starts on the first action only once the user has begun the next one and
still sends the request whole, is in [chunking.md](chunking.md).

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

## Measuring without the Mac

The suites above take over the screen, keyboard, mic and speakers. Two modes don't, so they run
while someone uses the computer:

- `scripts/e2e.sh sim`: the real engine and the real agent on a simulated Mac (`glide-sim`).
  Its apps live in memory (TextEdit, Calculator, Finder, 2048 in Chrome): an accessibility tree, a
  rendered screenshot, menus and shortcuts, a disk and a Trash. The simulated actions take as
  long as on a MacBook Pro (an app launch 450 ms, a look 40 ms, a screenshot 120 ms). Each case is
  checked on the app's state and timed from its trace, and what Glide sent the agent is logged.
- `scripts/e2e.sh quiet`: the app's voice cases on the same engine, with the speech helper
  hearing a virtual mic (`GLIDE_VOICE_VIRTUAL_MIC=1`): a quiet room at real-time pace plus the
  test's recordings, through the same path as the real mic. The cases that need the speakers
  (echo cancellation) are skipped.

On the real Mac and in quiet mode, the voice cases agree: end of speech → sent 0.07–0.10 s and
0.15–0.19 s with a TV, 0.83 s and 0.86–0.89 s for the paused request.

## Fewer steps (measured on the simulator)

- **Back from a pause, the screen comes with "continue".** Glide used to ask the model to look
  before acting; it always spent a step on it. Now the observation travels with the message,
  marked as current. Takeover and continue: 4–6 steps, 6.2–10.2 s → 2 steps, 5.5–6.1 s (4 of 4
  runs).
- **Every request comes with the screen.** A request about what's on screen ("rename notes.txt
  to plan.txt" with the folder open) used to start with the model looking: a step. Now the
  current observation of the user's app (never Glide's panel) goes with it, read off the UI
  thread in a few tens of ms. Rename: 2 steps, 3.8–3.9 s → 1 step, 2.5–2.7 s; the other cases
  are unchanged (they start by opening an app); cost about 10% more per request. A voice
  request reaches the agent ~50 ms later (the read).
- **A no ends it.** After the user declined a deletion, the model was told to "ask what they
  want instead", so it opened a second question. Now it stops and says what it left as it was.
  Trash refused: 3–4 steps → 2–3.

## Tried and not kept

- **Thinking off** (`MAX_THINKING_TOKENS=0`), on the simulator, 2 runs of 7 cases each way: the
  model's time per step stayed at ~1.4 s, and a case took a step more. At effort low it hardly
  thinks anyway.
- **Haiku instead of Sonnet.** All 6 tasks passed, about 10× cheaper, but not faster: some
  first answers took about 5 s, and it took more steps.
