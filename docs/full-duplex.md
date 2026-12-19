# Full-duplex research, and what it means for Glide

What recent work on full-duplex spoken dialogue (listening and acting at the same time,
taking turns like people do) says, measured against Glide's own logs. December 2026.

## The short answer

Glide doesn't need a speech-to-speech model like Moshi: its brain is Claude through the CLI,
and it answers on screen, not aloud. What it can take from the field is the **controller**
around a cascaded pipeline (recognizer → turn decision → agent), which the survey calls
*engineered synchronization*. Three ideas pay off, in this order:

1. **Decide the end of a turn from how the voice sounds, not only from the words and a
   timer.** This is where Glide loses the most time today (below).
2. **Tell a real interruption from a backchannel or someone else talking**, by who is
   speaking and what they say, not by loudness.
3. **Measure it the way the benchmarks do:** cut-offs (takeover rate) and time to respond,
   on the user's real speech.

## Where Glide stands (from the user's logs)

`/tmp/glide-diag` traces, 158 hands-free turns over five sessions: the time from the user's
last sound to Glide sending the turn.

| | ms |
|---|---|
| median | 1,702 |
| quarter of turns wait at least | 2,428 |
| quick commands ("Stop", "Keep going") | ~700 |
| "Open chrome", "Quit calendar", "Close the tab" | 2,783–3,037 |

The long ones are finished commands. The turn decision runs on the recognizer's *live*
reading, which has no punctuation yet ("Open chrome", where the final reading a moment later
is "Open chrome."), so `pause_kind` calls it **Open** (no end mark) and waits the learned
open-ended pause, ~3 s. Only commands in a fixed list get the short wait. Nothing is lost,
since the wait never cuts the user off, but most turns spend 1–3 s doing nothing.

Cutting that wait with a shorter timer is what broke voice before (early sends split
thoughts; see 3c35bd3). The research is about doing it without cutting anyone off.

## What the papers say

### End of turn: sound + meaning, not silence

- A fixed silence timeout (1–2 s) is still the common practice and the thing every paper
  beats ([VAP, Inoue et al. 2024](https://arxiv.org/abs/2401.04868)).
- **Smart Turn v3** (Pipecat/Daily, BSD-2): a Whisper-Tiny encoder with a linear head, ~8 MB
  int8 ONNX, ~12 ms on a modern CPU, up to 8 s of 16 kHz audio. It listens to the
  *waveform*: falling pitch, a drawn-out last syllable, breath. English: 94.3% accuracy,
  2.6% false "finished" ([announcement](https://www.daily.co/blog/announcing-smart-turn-v3-with-cpu-inference-in-just-12ms/),
  [model](https://huggingface.co/pipecat-ai/smart-turn-v3)). A
  [CoreML build](https://huggingface.co/aufklarer/Smart-Turn-v3.2-CoreML) exists, which fits
  Glide's Swift voice helper (no ONNX runtime in Rust needed). A Rust wrapper also exists:
  [wavekat-turn](https://docs.rs/crate/wavekat-turn/0.0.7).
- **LiveKit's turn detector**: a 135M text model over the transcript (and now audio too).
  It reads the *words* ("open chrome" is complete, "open chrome and" is not), ~400 MB
  ([blog](https://livekit.com/blog/using-a-transformer-to-improve-end-of-turn-detection)).
  Glide's `pause_kind` already does a small rule-based version of this.
- **Voice Activity Projection** predicts both speakers' next 2 s of voice activity from
  stereo audio, in real time on a CPU ([2401.04868](https://arxiv.org/abs/2401.04868)). It
  is built for two people talking; Glide doesn't speak back, so half of its signal is
  missing.
- A **1.1M-parameter hierarchical detector** reports 36 ms median detection latency vs.
  900 ms for Smart Turn v3, and labels backchannels too, but its training data and weights
  aren't public ([2603.13379](https://arxiv.org/html/2603.13379v1)).

### Acting before the turn is certain

- **Speculative Interaction Agents** start reasoning and even tool calls on streaming input,
  and correct them if the user changes course
  ([2605.13360](https://arxiv.org/html/2605.13360)). **Voice-Light** does the same in a
  cascade but keeps the speculative work hidden until the transcript and the turn check
  approve it; any change in the words throws it away
  ([2609.20995](https://arxiv.org/pdf/2609.20995)).
- For Glide this is limited: a message sent to the Claude CLI can't be taken back, so only
  local work can be speculative. Glide already reads the screen before sending and spends
  ~90 ms of its own after the turn ends. The gain is in the turn decision, not after it.

### Interruptions, backchannels, other voices

- The survey ([2509.14515](https://arxiv.org/abs/2509.14515)) and
  [WavChat](https://arxiv.org/abs/2411.13577) agree on the split: overlapping speech
  that *wants the floor* is an interruption; "yeah", "mm-hm", "okay" with no intent to take
  over is a backchannel. Plain voice-activity detection can't tell them apart, and causes
  needless stops.
- **Full-Duplex-Bench v1.5** tests four overlap cases: user interrupts, user backchannels,
  user talks to someone else, background speech
  ([2507.23159](https://arxiv.org/abs/2507.23159)). Systems split into "responsive" (react
  to everything) and "floor-holding" (filter overlaps); neither is right for every case.
- The hierarchical detector above tracks the **primary speaker by voice** (online speaker
  embedding, no enrollment) and passes only their speech on. That is the principled
  version of the TV/room filter Glide dropped in 3c35bd3, which judged by loudness and cut
  the user's own quiet words.

### How they measure

[Full-Duplex-Bench](https://arxiv.org/abs/2503.04721) scores automatically:
**takeover rate** (the system takes the turn during a pause it shouldn't: Glide's "didn't
wait for me to finish"), **response latency** after a real end of turn, and backchannel and
interruption handling. [v2](https://arxiv.org/abs/2510.07838) adds multi-turn, and
[v3](https://arxiv.org/abs/2604.04847) tool use and mid-utterance corrections, which is
closest to what Glide does.

## What to build, in order

### 1. An acoustic end-of-turn check (biggest win)

When the user goes quiet and the words don't trail off (`pause_kind` isn't Trailing), run
Smart Turn on the turn's audio (the last ≤ 8 s) in the voice helper, through CoreML.

- **Finished, with high confidence:** end the turn after ~300–500 ms instead of the learned
  1.4–3 s.
- **Not finished:** keep the learned wait (or longer). Nothing gets *shorter* on the model's
  word alone when the words trail ("open Safari and…").
- **Never cut off:** words that keep coming after an early end still join the same turn if
  they come before it's sent, as now. The model only shortens a wait; it never splits a
  thought that the words say is unfinished.

Expected on the logs above: the 2.8–3.0 s finished commands drop to ~0.5 s; the median
from ~1.7 s to well under 1 s. The cost is ~12 ms of CPU per pause and an 8 MB model.

To check it, the helper records each turn's audio to the diag folder (opt-in, local), so the
model can be replayed on the user's own speech: report cut-offs (any turn that would have
ended while the user still had words to say, from the later words in the log) and the wait
saved, before it ships. This follows the rule from the last regressions: real speech first,
synthetic clips second.

**Result on the user's own speech (Dec 20, 2026): not turned on.** About 5 minutes of real
use: 27 sent turns, 25 turn ends and 28 mid-thought pauses in the recording
(`examples/turn_replay`). Glide's learned waits had already come down to a median of 1.1 s
(mean 1.26 s) after a finished turn, so there was less to save than the earlier 1.7 s
suggested. And this user's mid-thought pauses often *sound* finished: the model was ≥ 0.9
sure at 12 of the 28, for example "Go to flash score and gro…" (0.93, then 670 ms of quiet)
and "…getting much better and faster" (0.96, 1.2 s, then "especially…").

| θ | wait | turns sped up | saved | cut-offs |
|---|---|---|---|---|
| 0.9 | 400 ms | 6 of 25 | 4.3 s | 5 |
| 0.95 | 300 ms | 4 of 25 | 3.3 s | 1 |
| 0.95 | 600 ms | 4 of 25 | 2.1 s | 1 |

No setting saves time without cutting the user off, which is the one thing that must not
happen, so `Settings::smart_turn` stays off. The wiring and the replay stay in the tree:
a newer model, or a few days of the user's speech showing otherwise, can be checked the
same way in a minute. With the current rule, words said just after a turn ends still
join it ("Okay" + "open notes" went as one request), and nothing was split in this
session.

### 2. Score the quiet e2e like Full-Duplex-Bench

Add **takeover rate** and **latency after the real end** to `scripts/e2e.sh quiet`: clips
with mid-thought pauses (must not end), finished commands said flat (must end fast),
trailing words, and a backchannel ("yeah") while the agent works (must not start a new
request). This makes the gain from step 1 a number, and catches a regression.

### 3. Backchannel vs. interruption while the agent works

While the agent acts, a lone "yeah", "okay" or "mm-hm" is acknowledgment, not a new request;
"wait", "stop" or "no, …" takes the floor. Glide already has `LONE_FILLERS` and the stop
words; the benchmark cases from step 2 decide whether more is needed.

### 4. Later: whose voice it is

Bring back the "someone else is talking" filter by speaker identity: a running voiceprint
of the user from their own turns, with no enrollment. Only after steps 1–2 give a way to
prove it never drops the user's words, since the loudness version did.

### Not worth it for Glide now

- End-to-end duplex speech models (Moshi, SyncLLM, Freeze-Omni, MinMo): they replace the
  brain, and Glide's brain is the user's Claude subscription.
- Sending speculatively to the agent: a CLI message can't be retracted, and the early send
  removed in 3c35bd3 split the user's thoughts.
- A 400 MB text turn model: the rules in `pause_kind` cover the words; the missing signal
  is the voice.
