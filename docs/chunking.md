# Head start: acting on the first part of a request while the rest is said

Hands-free, a request used to go to the agent only once the user had finished talking and paused
for as long as their words called for (1.1 s after a sentence, up to 2.8 s after "and…"). In a
long request, Glide did nothing while it was being said: in "Open TextEdit and write buy oat milk
and eggs for the weekend", the app came up 8 s after the first word.

Now a small model between the voice and the agent cuts what is being said into its actions,
while it's said, and the first one starts when nothing said after it can make it wrong:

- **Opening an installed app** ("open Notes and…", "go back to Chrome"): Glide opens it itself,
  while the user goes on talking, once the app's whole name is heard and followed by "and",
  "then", a comma, the next action, or 300 ms of quiet.
- **Going to a place that isn't on screen** ("go to my Gmail and open the email from Sarah…"):
  the agent gets just that part, but only once the user has begun the next action, and only if
  that place isn't already on screen.

When the turn ends, the agent gets **the whole request, once**, as before, with a note of what's
already done. That holds even when the recognizer changes its words at the end (it does: live
words are rough, "Open calculatorcul and"). Nothing the user says is cut out or sent in pieces.
`GLIDE_HEAD_START=0` turns it off. Code: `glide_core::chunk` (the model),
`glide_engine::headstart` (when to act), `route::message` (the whole request).

## Why not the earlier early send

`d4e2ace` sent a finished sentence at a pause, and `3c35bd3` removed it: people pause
mid-thought, the recognizer puts a full stop there, and half a thought went to the agent. A head
start never relies on a pause or a full stop to know an action is complete. It waits for the
user to begin the next one, or for a whole app name, which is right whatever comes next. And the
agent always gets the whole request at the end, so even a wrong cut doesn't split it.

## The model

Two linear classifiers. One asks, at each word, "does a new action start here?". The other asks
"what kind of piece is this?": `Go` (only goes somewhere), `Do`, `Say` (carries words to write or
send) or `Other` (chatter, corrections, conditions). The features are the words around the gap,
punctuation, and word classes. Only words that show how a sentence is built (verbs, joins,
pronouns, a few nouns such as tab, page, app) are named. Any other word is "a word", so the
model can't memorise names from its training set and then cut at every name it doesn't know (the
first version did: 40% of its cuts on real requests were wrong).

- 23k weights, 480 KB of text (110 KB zipped) built into Glide; ~0.1 ms a call, run on every
  partial transcript. No extra process, download or network.
- Trained on 60,000 generated requests (`examples/train_chunker.rs`). The generator mixes the
  recognizer's habits: no punctuation, stray commas and stops, cut-off partials, verbs inside
  dictated words ("tell Sarah I'll open the door and wait"), and relative clauses ("a website
  where there are games").
- On top of the model, two rules: the next action has to begin with an instruction (not "…the
  post *that I was* watching"), and a capitalised verb in the middle of a sentence is part of a
  name ("Open Sublime *Text*", "the Share and *Download* page").

Tried first: **Apple's on-device language model** (Foundation Models, on this Mac without any
setup). It took 280–780 ms a call and rewrote what was said: asked to split "Go to Gmail", it
answered "Open the Safari browser". That's too slow for every partial and not trustworthy.

### Scores

Test sets written by a separate agent, which didn't see the training phrasings:
`chunker/test.txt` (260 requests, used while building) and `chunker/test2.txt` (220, scored once
the model was done). "Head starts" are what Glide would start, word by word as the partials come:
right means exactly the first action, ending where the user's next action begins.

| | test (260) | test2, held out (220) |
|---|---|---|
| Where actions start: precision / recall | 83.5% / 79.6% | 78.9% / 91.2% |
| Kind of piece right | 86.4% | 94.9% |
| Head starts right | 41 | 83 |
| Head starts wrong | 1 | 3 before the name rule, 0 after |
| Possible head starts | 52 | 110 |

The name rule was added after test2 was scored, on its three mistakes, so the 0 is not a
held-out number. The single wrong start in test opens Terminal for "open Terminal cd into the
glide folder…", which is harmless. On 53 of the user's own requests with more than one action,
labelled by hand (kept on the Mac, not in the repo), 5 of 8 possible head starts were taken. The
one wrong one started "Okay, go to X" in "Okay, go to X and go.", which is also harmless.

`cargo run --release -p glide-core --example train_chunker` retrains it and
`… -- score [file] [-v]` scores it.

## Measured

**Simulated Mac, real agent** (`cargo test -p glide-sim --test agent -- --ignored spoken`):
a scripted speaker talks at 2.6 words a second, with live words about once a second, 0.3 s
behind, as Apple's recognizer reports them. Times are from the first word; medians of 3–4 runs
each, every run passed.

| said | talking | app up, before → after | done, before → after |
|---|---|---|---|
| "Open Calculator." | 0.8 s | 2.38 → 1.48 s | 2.86 → 2.40 s |
| "Open TextEdit and write buy oat milk and eggs for the weekend" | 4.6 s | 7.92 → 2.76 s | 10.4 → 10.0 s |
| "Open Calculator and … … work out 128 times 46" (a 2 s pause) | 5.1 s | 8.35 → 2.20 s | 11.0 → 10.5 s |
| "Go to my Gmail and open the email from Sarah about lunch and tell me what time she wants to meet" | 8.1 s | 11.27 → 4.67 s | 19.96 → 17.67 s, 3 → 2 steps |
| "Go to the Documents folder and create a new folder… please" (Documents on screen) | 6.2 s | n/a | 12.2 → 12.3 s (no head start) |
| "Open Calculator, no, sorry, open TextEdit and write good morning Sarah" | 4.2 s | 7.9 → 7.6 s | 9.4 → 9.9 s |

- An app now comes up while the user is still talking, 0.9 to 6.2 s sooner.
- A site that takes a moment to load (the Gmail case, a 1.2 s page) is loaded by the time the
  user finishes, which saves the agent a step.
- Handing the agent a place that's already on screen cost a step at first (12.7 → 13.8 s): the
  agent does that click in the same step as the rest. That's why a head start for the agent now
  needs a place that isn't on screen.
- The change of mind opens Calculator for a moment before TextEdit, and the result is right.

**Real recognizer** (`scripts/e2e.sh quiet`, case `the_app_opens_while_the_rest_is_said`):
Apple's SpeechAnalyzer hears "Open Calculator and work out twelve times twelve, then copy the
result." (4.5 s, `say`) through a virtual mic. Calculator opens at 4.4 s, before the speech ends
and 1.7 s before the whole request goes to the agent (6.1 s). Without a head start, the agent
would only begin then, so the app would be up about 1.5 s later still. Its live words were "Open
calculator**cul** and workout…", so the app opened on the settled "Open calculator and". The
whole request went once, with every word, and the agent was told Calculator is open.

### Fixed on the way

- A request ending in "please" ("…called Invoices 2026 please") waited the longest pause
  (2.8 s): "please" was taken as leading into more. Now it does that only alone or after a
  join ("Remove, please…").

## Known limits

- The model is English, like the speech settings Glide was measured with. With other words it
  finds no action to start, and Glide waits for the whole request as before.
- Live words reach Glide about once a second, so a head start can't come sooner than that.
- A head start for the agent goes only while Glide is idle. Mid-task, what the user says may be a
  correction, and it goes as a whole, as before.
