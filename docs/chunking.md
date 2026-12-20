# Starting while you're still talking

Say "make a folder called Trips and then open TextEdit and write…" and the folder is being made
while you're still on the rest. Glide doesn't wait for the end of what you say to start on its
first action.

## How

On every new partial transcript, Glide asks a small LLM, the agent provider's fastest model
(Haiku with Claude), one question: can the first action in what's been said so far start now?
It answers with the action's exact words and whether it only goes somewhere ("go") or does
something ("do"), or says to wait (`crates/glide-engine/src/judge.rs`, its instructions in
`judge.txt`).

- **A move** ("open Calculator", "go to my Gmail") starts once it's complete and the user has
  gone past it: "and", "then", a comma, a full stop, or a pause. It's harmless, and the whole
  request still follows.
- **A thing to do** ("make a folder called Trips", "search for flights to Lisbon") starts only
  once the user has begun the next action, its verb heard.
- **Anything that may still go on waits**: a name ("the folder named Draft and Send"), words to
  write or say ("reply saying…"), chatter, or something unclear.

Glide then opens an installed app itself, when that's all the move is and Glide is free.
Otherwise the agent gets that part: as a new request, or, while it works on something, as words
said while it works. When the user's turn ends, the agent gets the whole request, once, with a
note of what it already has.

Two rules stand over the model, for safety. Nothing starts once what follows takes it back ("open
Safari, no, Chrome", "wait", "actually", "I mean"). The whole request always goes at the end, so
nothing is lost and nothing is sent half-said.

The model's words must still be what's being said when its answer comes back (the recognizer
fixes words as it goes: "calculatorcul" becomes "calculator"). Two sessions are kept warm, each
primed with a throwaway question, so a new partial never waits behind the answer to an older one.
A warm answer takes about half a second.

`GLIDE_HEAD_START=0` turns it off. The voice log (`voice-log.jsonl`) records, for each request,
what started early, how long the model took to decide, and how many times it was asked.

## Measured (2026-12-21)

The rules version (a trained linear chunker plus hand-written conditions, idle only, moves only)
against the model version, on the same cases.

**Simulated Mac** (real agent; median of 2 runs; first action visible / task done):

| case | rules | judge |
|---|---|---|
| mid-task: "Also open Calculator and work out 128 times 46" | 9.33 s / 12.44 s | 5.60 s / 12.79 s |
| do first: "Make a new folder called Trips… and then open TextEdit…" | 10.96 s / 14.83 s | 7.64 s / 13.57 s |
| change of mind: "Open Calculator, no, sorry, open TextEdit…" | 7.63 s (opened Calculator first) / 9.93 s | 5.02 s (TextEdit only) / 9.55 s |
| "Open Calculator." | 1.45 s / 2.38 s | 1.71 s / 2.41 s |
| "Open TextEdit and write…" | 1.87 s / 9.99 s | 2.42 s / 10.43 s |
| "Open Calculator and … … work out…" | 1.87 s / 10.52 s | 2.42 s / 10.88 s |
| "Go to my Gmail and open the email from Sarah…" | 3.84 s / 15.12 s | 4.68 s / 15.91 s |
| "Go to the Documents folder and create…" | – / 11.87 s | – / 11.96 s |

**Real Mac** (Apple's recognizer on recorded speech, `scripts/e2e.sh quiet`; 3 runs each):

| case | rules | judge |
|---|---|---|
| "Open Calculator and work out twelve times twelve…" (4.5 s said): Calculator open | 2.21 s | 2.76 s |
| "Make a new folder called Trips… and then open TextEdit…" (6.4 s said): first part to the agent | 7.8 s (after the end) | 4.79 s |

The model starts more kinds of things, mid-task too, and gets corrections right. A plain "open
an app" is 0.3–0.8 s later than the rules opened it: the model's round trip.

**The judge alone**, on 220 held-out requests written apart from it (`judge/test2.txt`, asked at
the words around the first action's end: 992 questions; `scripts/judge-eval.py`):
503 starts right, 37 missed, 14 wrong. Of the 14: 7 answers that weren't JSON (nothing starts),
6 complete moves started before anything followed them (the move was right), and 1 bad cut
("go to the Share" of "the Share and Download page"). Median answer 548 ms.

## Tried before

- **A trained classifier** (two linear heads over closed-class words, then a third for "start
  now"), with rules around it: fast (microseconds) but most decisions were the rules', which
  started only moves, and only when Glide was idle. Replaced by the model.
- **Apple's on-device model**: 280–780 ms, and it rewrote commands ("Go to Gmail" → "Open the
  Safari browser").
- **Sending at a pause** (d4e2ace, removed in 3c35bd3): half thoughts went to the agent as whole
  requests.
