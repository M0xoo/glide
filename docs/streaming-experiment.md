# Experiment: streaming the screen to the agent (as Skydive does)

**Result: on Claude, every image in the conversation makes each later model call ~0.7 s
slower (with tools defined). Streamed frames never saved enough steps to pay for that, on
the sim or the real Mac. The experiment's code (`GLIDE_STREAM_*`) was removed; this is the
record of what it measured.**

## What was tried

`crates/glide-engine/src/stream.rs`. While a task runs, Glide takes a frame of the screen `fps`
times a second and drops frames that haven't changed. Claude takes no input while it writes, so
the frames reach it with its next tool result. Settings:

- `GLIDE_STREAM_FPS`: frames per second.
- `GLIDE_STREAM_WIDTH`: frame width in px (default 1024).
- `GLIDE_STREAM_PER_RESULT`: how many frames go with one result, newest first (default 3).
- `GLIDE_STREAM_AFTER`: which tools' results carry frames (default all).
- `GLIDE_STREAM_VIA=message`: send the frame as a user message instead of inside the tool result.
- `GLIDE_STREAM_DUMP`: a folder to save every frame to.

Skydive streams video into a realtime model that watches while it acts. Claude has no live video
input, so a frame can only reach it between two of its steps.

## Why it's slower: measured

**In Glide (sim):** each tool result that carried frames added ~1.2 s to the *next* model step,
including steps like `finish_task` that do nothing on screen. The step after that was ~1 s
slower too, with no new image in it. The prompt cache worked throughout (third call: 85 new
tokens, 10.5k read from cache), so the time isn't spent on new tokens. Frame size made no
difference: 1024 px and 512 px cost the same. Sending the frame as a user message instead of
inside the tool result was worse: the model then called `observe` more (8 looks against 2).

**Bare `claude` CLI probe:** 4 short turns, with and without one screenshot in turn 1. Times are
per turn:

| session | text-only turns | turns after the image |
|---|---|---|
| no tools | 0.75–0.83 s | 0.94–1.39 s |
| tools defined (as in Glide) | 0.79–0.95 s | 1.22–2.03 s |

So an image anywhere in the conversation makes **every later call** slower, more so with tools
defined. It's the API's behaviour, not Glide's code. A streamed frame has to save a whole step
(~1.4 s) to break even, every time.

## Numbers

**Sim, 14 everyday cases, real agent (Sonnet, effort low):**

| setup | total | steps | cost |
|---|---|---|---|
| off | **73.6 s** | 33 | $0.21 |
| 1 fps, newest frame, only after `act`, 1024 px | 101.1 s | 36 | $0.23 |
| same, 512 px | 92.0 s | 31 | $0.19 |
| same, frame sent as a message | 110.8 s | 39 | $0.24 |
| 1 fps, up to 3 frames after every tool (first try)¹ | 143.2 s | 43 | $0.49 |

¹ From the first round: a different set of 14 cases (2048 in, `pick-pointer` out), whose
off-run total was 104.8 s.

**Real Mac (`scripts/e2e.sh agent`), one run each:**

| case | off | streaming (1 fps, after `act`) |
|---|---|---|
| TextEdit note | 5.7 s | 8.2 s |
| Finder folder | 9.6 s | 23.4 s (6 tools against 3) |
| trash, answer no | 13.8 s | 14.2 s |
| takeover, then continue | 23.5 s | 26.5 s |
| correction mid-task | 7.8 s, FAIL | 18.2 s, PASS |

**2048 (sim, game board, 3 runs each):** off, the game ended on its own in 37–55 s. With
streaming, all 3 runs hit the case's 60 s cap with the game still going, and the model's time
rose from 30–44 s to 38–51 s.

## Where the extra context did help

In the correction case the agent saw its own typing in the frame, and in that one run it got
the correction right with streaming on. That's one sample. A frame can also stand in for a
`screenshot` the agent would take anyway: that call puts an image in the conversation all the
same, so the frame then saves a whole step at no extra cost. Neither the sim nor these real
tasks had such steps (the agent looked by itself 2 times in 33 steps on the sim, 1 time in the
real suite), because the screen text Glide already sends with every request and every `act`
covers them.

## If it's tried again

- Send a frame only when the screen text can't describe what's there (a canvas, a video, a
  page with no accessibility tree), i.e. only where the agent would otherwise take a
  screenshot.
- Or use a model with live video input (what Skydive runs on). With Claude's turn-by-turn API,
  images in the conversation are a cost on every later step.
