# What makes Skydive fast, and what Glide can take from it

Research, 2026-12-20. OpenAI publishes few internals. The rest comes from teardowns of the Mac
client, telemetry tests and open-source rebuilds (sources at the end); treat their figures as
reported, not verified.

## How Skydive works

1. **One model session that never stops, fed video.** The Mac client streams the desktop as
   H.264 video (scaled to 900 px high) over WebRTC, at 1–4 frames a second depending on how
   much the screen changes. The model takes video, audio and text as one token stream:
   speech isn't transcribed first. OpenAI "optimized our inference stack to stream real-time
   audio and images to the model as fast as possible". Frames go into a model that is already
   running, which avoids ~200 ms of per-request overhead.
2. **Actions stream out and run on arrival.** The server streams JSON command batches (17
   commands: move, click, drag, type, hotkey, launch…). Each one arrives as `begin` → `delta` →
   `ready`, and the client runs it at `ready` while the rest is still coming: "31 ms after
   arrival". The model "outputs nothing most of the time".
3. **Timestamps keep it safe.** Every frame is timestamped and every command carries the
   timestamp of the frame it was based on, so stale commands are dropped. When the user takes
   over, the client sends a `nack` and the server drops its queue and replans.
4. **A model trained for this**, at low reasoning: reportedly a modified GPT‑6.1 Terra with an
   action head (unconfirmed). Measured: 502 ms from a dot turning green to the click; it takes
   in about 3–5 frames a second of what it's shown.
5. **It starts before you finish talking.** It "will often start working on the first step of
   a task while you're still describing the full request".
6. **Memory in files, not in history.** It keeps notes and preferences in a small file system it
   can search, rather than in a long conversation.

The open-source rebuilds point the same way:

- **Freefall:** runs each action line as soon as it's complete; fixed local commands take 1 ms.
- **Opensky:** fixed commands skip the model entirely (a scroll in 266 ms).
- **OpenSkydive / Dexter:** a small fast "motor" model acts every ~100–150 ms while a slower
  planner thinks in the background.
- **NightWatch and AOI (papers):** a lightweight monitor watches the screen stream and passes
  the agent only sparse events.

OpenSkydive also reports that rebuilding "a streaming loop on the public API with the same
model" cut typed-command latency from 2.9–3.5 s to 0.56–0.62 s.

## Why Glide's frame streaming was slow, in that light

Skydive's speed comes from points 1 and 2, the model and the inference stack, not from sending
pictures. On Claude, every step is a new request that reads the whole conversation again from
the prompt cache. Measured with the bare CLI: with tools defined, a single image anywhere in the
conversation makes **every later call ~0.7 s slower** (`docs/streaming-experiment.md`). Glide
sent Skydive's input (frames) into a model without Skydive's inference stack, so it paid for the
pictures on every step and got none of the speed.

## What transfers to Glide on Claude

| Skydive idea | Glide today | What to do |
|---|---|---|
| Actions run as they stream out (`ready` → run) | Waits for the whole `act` tool call, then the MCP round trip | **Run each action as soon as its JSON object closes in the streamed tool input.** Glide already gets the partial stream (`--include-partial-messages`). On "open chrome" via the model: the action starts ~0.6 s sooner (at the first token + a few, not at 1.3 s); in a batch, the first click doesn't wait for the last one to be written. |
| Watch the screen continuously | Reads the screen once per request and after each `act` | **Stream text events, not images** (AOI / NightWatch): a local watcher turns screen changes into short timestamped lines (front app, window title, focused field, dialog opened, page loaded) that go with the next result. Text is cached and cheap; images cost ~0.7 s per later call. |
| Timestamped frames, stale commands dropped | The gate holds actions while the user talks | Tag each streamed action with the observation it was based on; drop it if a newer event conflicts (a dialog appeared). |
| Fixed commands skip the model | Done for "open <app>" (0.31–0.39 s on the real Mac) | Add the next most common ones from `voice-log.jsonl`: scroll, close tab, go back, switch to an app. |
| Starts before the user finishes | Tried and removed in 0.6 (recognizer finalized early, misheard) | Revisit only for what's safe: open the named app on the first clear words while the rest is still being said. |
| Memory in files | `remember` / profile exists | Nothing new needed. |
| Fast motor model + slow planner | One model for both | Out of reach on the Claude CLI today; local fast paths are the cheap stand-in. |

**Recommended next experiment:** run actions as they stream out of the model (row 1). It's the
largest gain that works on Claude and needs no new model. Then stream text events (row 2) in
place of the frames.

## Result: running actions as they stream (built, measured)

`crates/glide-engine/src/tools/early.rs` runs each `act` action as soon as its JSON object
closes in the streamed tool input (`input_json_delta`), before the call is complete. Turn it off
with `GLIDE_EARLY_ACT=0`. An action is held for the normal `act` call when:

- the user took over, spoke or is talking;
- a question is open;
- the action deletes something;
- it is a wait over 1 s;
- the app or window in front changed since the model last saw it (the stale check).

All of these held actions in real runs.

| Measure | Early act on | Early act off |
|---|---|---|
| Sim, first action of an `act` call | 237 ms *before* the call arrives | 138 ms *after* it arrives |
| Sim, time inside `act` calls | 5.5 s | 6.7 s |
| Sim, 14 cases total | 70.1 s | 69.9 s |
| Real Mac, 6 act cases total | 54.4 s | 55.6 s |

Each `act` call's actions start about 0.35 s sooner, but whole tasks are no faster. The model
writes a batch in a few hundred ms, so the call arrives soon after its first action, and the
time between calls (the model thinking) is unchanged. Skydive's per-action win comes from its
model emitting one small command at a time against a live stream, not from the client alone.

The extra sim failures with early act on were not caused by it: no `act` call ran in those
cases. The model answered in plain text rather than calling `tell_user`, and Glide hides
plain text, so the answer was empty. This was already happening and needs its own fix.

## Sources

- OpenAI, [Meet Skydive](https://openai.com/index/meet-skydive/)
- Boris Tseitlin, [Putting OpenAI Skydive in context](https://borisagain.substack.com/p/the-future-is-real-time-action-putting) (client teardown: H.264, 1–4 fps, command batches, timestamps, nack)
- [How live computer use works](https://openskydive.ai/how-it-works/) (WebRTC, 31 ms, ~200 ms per request, public-API rebuild 0.56–0.62 s, motor/planner split)
- 36Kr, [Skydive reverse-engineered](https://eu.36kr.com/en/p/4114212328785665) (502 ms reaction, 3–5 fps taken in, Freefall, Opensky 266 ms)
- [Freefall](https://starlog.is/articles/ai-agents/walidboulanouar-freefall) and [AlphaSignal on Freefall](https://alphasignal.ai/repo/freefall-brings-open-source-voice-mac-control-to-challenge-openai-s-skydive) (line-by-line streaming execution)
- [Toloka](https://toloka.ai/blog/openai-skydive-computer-use/), [Latent Space](https://latent.space/p/ainews-template-substack-style-6ccd999f58f86e89/), [VibeLeaderboard](https://www.vibeleaderboard.ai/articles/openai-skydive-live-video-computer-use)
- Papers: [NightWatch, "Don't Sleep, Keep Watch"](https://arxiv.org/pdf/2611.28947); [AOI](https://www.alphaxiv.org/overview/2606.29472); [swoop](https://raw.githubusercontent.com/FSQ-lab/swoop/main/README.md)
