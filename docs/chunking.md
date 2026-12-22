# Starting while you're still talking

Say "make a folder called Trips and then open TextEdit and write…" and the folder is being made
while you're still on the rest. Glide doesn't wait for the end of what you say to start on its
first action.

## How

**Hearing it sooner.** Apple's SpeechTranscriber, which has the last word on what was said, reports
new words only once every 960 ms. So Glide's helper runs Apple's dictation recognizer beside it, on
the same audio (`EarlyEar` in `crates/glide-voice/helper/main.swift`): new words about every 240 ms,
0.5–0.8 s sooner. They're rougher, so they only decide what may start. It's used only if its model
is already on the Mac (never a download); `GLIDE_VOICE_EARLY=0` turns it off.

**Deciding.** Each time words come in, Glide asks a small LLM, the agent provider's fastest model
(Haiku with Claude), one question: can the first action in them start now? It answers with the
action's exact words and whether it only goes somewhere ("go") or does something ("do"), or says to
wait (`crates/glide-engine/src/judge.rs`, its instructions in `judge.txt`).

- **A move** ("open Calculator", "go to my Gmail") starts once a word has followed it, or the user
  goes quiet there. "Go back" was "go back to Wisp" in 13 of 15 real requests, so the last word
  heard is never taken for the last one, and "to", "in" or "um" after it isn't past it yet. The
  model's answer is kept, so the quiet starts it without asking again. An installed app
  named in full ("open Calculator") doesn't wait: nothing said next makes it another place.
- **A thing to do** ("make a folder called Trips", "search for flights to Lisbon") starts only
  once the user has begun the next action. The model names that action's verb, or the "then" that
  announces it, and Glide checks it was really said after the first: otherwise it now and then
  takes "a folder called Invoices" as over just before "2026", or "…called Trips" before "in my
  Documents". "and" alone isn't enough ("Trips and Falls").
- **Anything that may still go on waits**: a name ("the folder named Draft and Send"), words to
  write or say ("reply saying…"), chatter, or something unclear.

**One part after another.** Once a part has started, the model is asked about the words after it,
so each part starts as it's said, not only the first (up to 6 a turn). An agent still on the part
before gets the next with its next tool result.

**Thinking in the pause.** The last thing said has nothing after it, and a turn ends only after a
pause (1–1.7 s, learned from the user). 350 ms into a pause after words that sound finished, the
agent gets the whole request and starts thinking, but whatever it wants to do, except look, waits
until the turn has ended (`headstart::hold`). They were done: it's most of a step ahead. They go
on: what it planned is refused and it gets the whole.

**Things to do get ready before they may start.** When the model says the first action is a thing to
do, the agent is given it at once, on hold, as soon as "and" follows it (or the user pauses, without
waiting for the model's next word). It has usually planned the first step by the time the next verb
or "then" lets it go (`headstart::waits`). A question the agent has meanwhile would stand in the way
of all they say next, so it's told to wait, and hears when they're done.

**Handing over.** When the next part only opens an app or a site, Glide does that itself the moment
the agent is done with the one before. The agent says so with `last` on its last action:
opening it any earlier put the new app over a folder half made.

**Two recognizers.** The main one's words are used wherever it has them, and the quicker one only
adds what comes after: where both have heard it, the main one is right more often. When words
change after they were acted on, Glide finds its place again by the words around it.

**With Claude, the words are Claude's.** Apple's recognizers can be far off for an accent: "open
chess.com and go to my Gmail" came out "You and us, at jess dot com and go to my Chimney", and
"che.com" was opened for "chess.com". Claude Code's dictation, which already had the last word on what's
sent, also draws its words in its prompt as they're said, about as soon as Apple's. Glide reads them off
that hidden terminal (`claude.rs in_prompt`), puts back a first word clipped as its mic opened, and
goes by them for all of the above (`relay.rs Turn::so_far`). Apple's are used where Claude has none,
falls behind, or hears something else than the user (a video).

**Knowing the places.** While the user talks, Glide reads what's open (each app with windows, and
Chrome's tab titles) and keeps where it was asked to go before (`places.tsv`: app and site names
only, 60 at most, for 60 days). The names go to the quicker recognizer, the only one that uses
them, and to the agent as a `[Places]` note: a hint, never a rewrite of what was said. Only
Chrome-family windows whose own title shows they aren't private are read; for Safari, Firefox and
everything else the app's name is all that's passed on (`crates/glide-desktop/src/macos/places.rs`).

**Without a model.** "Scroll down", "scroll up" and "close this tab", said on their own, are done
at once (`glide_core::quick`). Closing needs a browser in front at that very moment, and never
happens while they're still talking.

Glide then opens an installed app, a web address said as one ("chess.com"), or a well-known site by name (Gmail, X, YouTube…), itself, when that's all the move is and Glide is free.
Otherwise the agent gets that part: as a new request, or, while it works on something, as words
said while it works. When the user's turn ends, the agent gets the whole request, once, with a
note of what it already has.

Two rules stand over the model, for safety. Nothing starts on the last word heard while they go on
(above), nor once what follows takes it back ("open
Safari, no, Chrome", "wait", "actually", "I mean"). The whole request always goes at the end, so
nothing is lost and nothing is sent half-said.

The model's words must still be what's being said when its answer comes back (the recognizer
fixes words as it goes: "calculatorcul" becomes "calculator"). Three sessions are kept warm, each
primed with a throwaway question, so a new partial never waits behind the answer to an older one.
A warm answer takes about half a second.

`GLIDE_HEAD_START=0` turns it off. The voice log (`voice-log.jsonl`) records, for each request,
what started early, how long the model took to decide, and how many times it was asked.

## Measured: live (2026-12-21)

Before (0.11.0: one start a turn, moves once gone past) against after. Times from the first word.

**Apple's recognizer on recorded speech** (`scripts/e2e.sh quiet`, side by side, median of 3 or more):

| case | before | after |
|---|---|---|
| "Open Calculator and work out…" (4.5 s said): Calculator open | 2.75 s | 2.2–2.5 s |
| …the request with the agent | 5.84 s | 5.05 s (thinking; it acts once they're done) |
| "Make a new folder called Trips… and then open…" (6.4 s said): first part with the agent | 5.20 s | 4.7 s |

**Simulated Mac** (real agent; median of 3 runs each; first action visible / done):

| case | before | after |
|---|---|---|
| "Open Calculator and then make a new folder… and then open TextEdit and write… and then tell me…" (12.3 s said): folder and TextEdit both up | 19.1 s / 26.1 s | 10.0 s / 16.3 s |
| "Open Calculator, no, sorry, open TextEdit…" | 5.0 s / 8.8 s | 3.3 s / 7.7 s |
| "Make a new folder called Invoices 2026 in my Documents folder" (nothing after it) | 8.0 s / 9.2 s | 6.9 s / 8.2 s |
| "Go to my Gmail and open the email from Sarah…" | 4.3 s / 13.1 s | 3.5 s / 11.0 s |
| "Open TextEdit and write…" | 2.4 s / 9.1 s | 2.0 s / 7.9 s |
| "Make a new folder called Trips… and then open TextEdit and write…": the folder made | 6.8 s / 16.4 s | 7.2 s / 11.9 s |
| "Open Calculator." | 1.7 s / 2.4 s | 2.0 s / 2.7 s |
| mid-task: "Also open Calculator and work out…" | 5.5 s / 18.0 s | 5.5 s / 17.3 s |

The last three first actions aren't quicker. The folder now waits for "then" where it used to start
at "and", which was a guess; the next part starts sooner. One app and nothing else was already as
quick as the model answers (1.7 s in the run of three on a quieter Mac). An agent in the middle of
an action hears the words with its next result.

**Said in a room.** The cases above are clean. A sentence played through the speakers and heard by
the real recognizers (`crates/glide-sim/tests/heard/room.jsonl`, 9 s with two pauses and an "uh";
six runs each, alternating) showed what they hide: the quicker recognizer heard "Delta" for "go
to", won over the main one, and every later part waited for the end.

| "Open Chrome and go to chess.com. Then make a new folder called Trips, uh, and then open TextEdit and write hello." | clean-speech version | now |
|---|---|---|
| chess.com up | 3.5 s | 2.7 s |
| folder made | 12.5 s | 10.4 s |
| all done | 17.8 s | 14.4 s |

**Things to do, started while they talk** (2026-12-22; real agent, median of five runs each, twelve for four things in one breath). Times from the first word:

| case | shows | before | now |
|---|---|---|---|
| "Open TextEdit and write buy oat milk and then open Calculator and click on seven and then…" (12 s) | the words typed | 6.2 s | 5.2 s |
| Said in a room (9 s) | folder made | 10.3 s | 9.1 s |
| "Make a new folder called Trips… and then open TextEdit…" | folder made | 7.0 s | 6.7 s |
| Four things in one breath (12.3 s) | folder and TextEdit both up | 10.1 s | 8.4 s |
| One thing to do, nothing after it | folder made | 6.9 s | 7.0 s |

The end comes no sooner than before (within the runs' spread), and one thing with nothing after it
still waits for the pause that ends the turn. A part takes the agent 1 to 2.5 s once it's let go.

How the agent is told matters: "true when these actions complete all you've been asked" made it turn
"write packing list for Lisbon" into a list of its own in 13 of 14 runs. As it's worded now, 1 of 12
(3 of 12 before).

**The judge alone**, on the held-out set (1,205 questions, now also a word before the end): 634
starts right, 38 missed, 26 wrong. Of those, 24 are moves, mostly begun a word early ("go to the
GitHub notifications", then more), and 2 are things to do started at "…, then", right words, where
the labels wait for the verb.

**Cost.** The second recognizer takes about 0.05 of a core while listening to speech. The third
judge session is one more `claude` process (~150 MB). More questions are asked a turn.

A move can start before a change of mind is heard: "Open Calculator, no…" may show Calculator
first. The agent still gets the whole request.

## Measured: rules against the model (2026-12-21)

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
