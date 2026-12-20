# Watching a window over time

`watch` lets the agent follow a video, a live score, a build or an upload without taking a
screenshot every second. Glide does the looking on this Mac, and only text reaches the model:
when a condition holds, or as a short timeline at the end. A `then` script can act the moment
the condition holds, without a round trip to the model.

```json
{"app": "Google Chrome", "until": {"text": "Skip Ad"}, "then": [{"do": "click", "at_text": "Skip Ad"}], "repeat": true, "duration_s": 1800}
{"until": {"said": "thanks for watching"}, "mode": "summary", "duration_s": 300}
{"until": {"gone": "Uploading"}}
{"stop": 12}
```

## How it works

```
Glide.app ── glide-watch (Swift helper, crates/glide-watch/helper/watch.swift)
               ScreenCaptureKit: one window, 2 frames/s, plus that window's sound
               each frame:   9×8 difference hash (new scene?) + 320 px grey thumbnail (anything changed?)
               changed:      Vision OCR, lines with their boxes  (a new scene at once, other changes ≤ 1/s)
               sound:        SpeechTranscriber, phrases with their times
           ── glide-watch (Rust)
               until.rs      the condition, checked on every read and phrase (re-armed for `repeat`)
               spot.rs       where text was read, in screen points, for `at_text` clicks
               digest.rs     the timeline the agent gets
               session.rs    runs the helper, ends on hit / time / stop / window gone
           ── glide-engine tools/watch.rs
               `watch`, `watch_frames`; `then` runs through the same checks as `act`
```

- **Frames:** each frame is shrunk to a 9×8 grey thumbnail and given a difference hash: a bit set where a pixel is brighter than its neighbour, so scaling, compression and small shifts don't change it. It is also shrunk to a 320 px grey thumbnail. A new scene is 12 or more of the hash's 64 bits flipped. A change is 4 or more thumbnail pixels moving by more than 24 levels, which is enough to catch a 30 pt digit changing in a 1440 pt window. Only changed frames are read with OCR.
- **The timeline:** each line of text appears once, when it first showed. A line revealed a word at a time is kept once, whole. Two lines that differ by at most 25% of their characters count as one line read twice. Lines whose digits differ are never merged: "Score 1-0" and then "Score 2-1" is news. An on-screen line of 3 or more words counts as a caption, and is left out, when 70% of its words were said within ±10 s. Scenes with fewer than 40 new characters are offered as pictures (`watch_frames`).
- **Conditions:** text is matched as whole words, ignoring case and punctuation. After a hit, the condition must stop holding before it can hit again, so a `repeat` script runs once each time a button shows up, not on every frame while it stays up.
- **Scripts:** a `then` script uses the `act` format, plus `{"do": "click", "at_text": "…"}`, which clicks where that text was read. Element ids from an earlier `observe` are stale by the time a watch fires. Scripts go through `act`'s checks: none while the user has taken over, deletions confirmed first, held while the user is speaking. A script that runs while the agent is idle leaves it idle.
- **Waiting for a watch:** `act` refuses a batch made only of waits while a watch runs. The result arrives as a message, so the agent ends its turn instead.
- **Permissions:** the helper is part of Glide.app, so the app's Screen Recording permission covers it.

## Measured

`scripts/e2e.sh watch`, or `GLIDE_E2E_APP=/Applications/Glide.app cargo test -p glide-e2e --test watch -- --ignored`
when the test build has no Screen Recording permission. The setup: the real Glide, the real
agent (Claude), and Chrome with a profile of its own, on a 1440×900 display.

**YouTube video** ("Rust in 100 Seconds", 2:28, narration with code on screen), watched until
"thanks for watching" was said:

| | watch | 1 screenshot a second |
|---|---|---|
| tokens a minute of video | **~1.8k** (3,494 for 1:57, read from Claude's usage) | ~104k (1,728 per 1440×900 frame) |
| frames looked at a minute | 119 | 60 |
| frames read (OCR) a minute | 59 (225 ms each, ~22% of one core) | – |
| new scenes a minute | 4.1 (9 on the earlier, fuller run) | – |
| pictures offered | 2 | – |
| trigger | "thanks for watching" fired at 1:54, the video's end | – |

The summary covered all four checked topics: memory, borrowing, the compiler and cargo. It
also named the details, such as ownership, `mut`, stack and heap, the borrow checker, crates
and `rustc`. Across three runs the timeline shrank from 15.1k to 7.5k characters as the
digest learned word-by-word reveals, misread repeats and captions. Claude's usage put 2.19
characters to a token on this OCR-heavy text.

**A button shown at a random moment**, clicked by a `then` script (`until: {text: "Continue"},
then: [{do: click, at_text: Continue}]`). The page timed itself:

| run | seen after it showed | script ran after seen | clicked after it showed |
|---|---|---|---|
| 1 | 345 ms | 122 ms | 475 ms |
| 2 | 581 ms | 125 ms | 713 ms |

Seen = up to 500 ms waiting for the next frame (2 frames a second) + the OCR read (~200 ms).

**Video file** (`tests/assets/slides.mp4`, made with `assets/make-slide.swift`): every one of
the 7 text changes was caught on the frame it showed (the score from 0:08 to "Final 2-1" at 0:41).
A minute of video took 2.8 s to process and came to 1,200 characters, narration included.

## Shortcuts and limits

- For a video with captions or a transcript (YouTube's "Show transcript"), reading it with
  `observe` is faster and exact. The prompt says so.
- A window that's hidden or behind others may not be redrawn by its app. Chrome stops
  painting covered windows, so a watch sees changes when the window is visible.
- Positions come from the window's frame when the watch started. A window moved during a
  watch makes `at_text` clicks miss.
- The page around a video (recommendations, comments) is in the first frame's text. It's
  read once, but cropping to the player would save that.

## Research

- Difference hashing for near-duplicate frames: Krawetz, "Kind of like that" (hackerfactor.com, 2013); also used for keyframe selection in video retrieval.
- Keyframes plus OCR plus ASR as a model's view of a video, instead of dense frames: VideoAgent (Fan et al., ECCV 2024) and "A Simple LLM Framework for Long-Range Video QA" (Zhang et al., 2023), where text captions of sampled frames beat feeding the frames.
- Event-driven capture: ScreenCaptureKit only delivers a complete frame when the window's pixels changed. Idle frames carry no image, so a still screen costs nothing.
