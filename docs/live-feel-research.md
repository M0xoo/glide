# Right intent, fast start, live feel

Research, 2026-12-22. Papers and rival code read against Glide's own voice log (547 requests,
19–22 Dec) and one real 5-minute recording. It adds to [chunking.md](chunking.md),
[full-duplex.md](full-duplex.md) and [skydive-research.md](skydive-research.md); what they
already cover isn't repeated.

## The short answer

Glide's biggest problem now is starting on the wrong thing, more than starting late. Two causes
are measurable, and both have a fix that was tried here:

1. **Early starts jump on half a destination.** 15 of the 51 turns with an early start began on a
   bare "go back"; in 13 the user was saying "go back **to** …".
2. **The main recognizer ignores the names Glide gives it.** The hints work only in the second one.

## Built and measured (2026-12-22)

All six ideas are in. Old is 0.13.0, new is this change, run side by side.

**Simulated Mac** (real agent and judge, spoken word by word; median from the first word; old 6 runs,
new 4). App up / all done:

| said | old | new |
|---|---|---|
| "Okay go back to TextEdit and write good morning Sarah" | 6.7 s / 9.5 s | **3.0 s** / 9.0 s |
| …what started early | "go back" (6 of 6) | "go back to TextEdit" (4 of 4) |
| "Go back to test at it and write…" (TextEdit misheard) | 7.3 s / 11.4 s, a wrong start in 6 of 6 | 7.5 s / 10.7 s, none in 4 |
| "Scroll down": the page moves | 2.5 s | **0.9 s**, no model |
| "Open TextEdit and write…" | 1.9 s / 9.7 s | 1.9 s / 9.9 s |
| "Open Calculator." | 1.9 s / 2.5 s | 1.9 s / 2.5 s |
| "Open Calculator, no, sorry, open TextEdit…" | 3.4 s / 7.8 s | 3.4 s / 7.7 s |
| "Make a new folder called Trips… and then open TextEdit…" | 6.9 s / 13.1 s | 6.9 s / 12.0 s |
| mid-task: "Also open Calculator and work out…" | 4.6 s / 15.0 s | 4.4 s / 14.4 s |
| "Go to the Documents folder and create…": first action | 3.3 s | 3.7 s |
| four things in one breath | 8.7 s / 16.6 s | 8.7 s / 17.3 s |

Every run ended right, old and new. The last two rows are the cost: a place that isn't an app waits
for one more word, and the longest request ended 0.7 s later, inside the runs' spread.

**The real 5-minute recording** (real recognizers and judge, an agent that only records, on a
simulated desktop; three rounds). Bare "go back" starts: old 3, 2 and 3. New: 1 in the first round
("go back | to his": the judge cut before "to"), which led to the rule that "to" isn't past it yet;
0 and 0 since.

**What it did not fix: hearing the name.** "Go back to Wisp" reached the agent, as the words or as
another reading, 1, 2 and 0 times (old) against 2, 1 and 2 (new). Too few to call, and it still starts
on "go back to Lisp" or half a site's name at times. The agent has the list of places for those.

**Two tries on the way.** Waiting a word for every move made "Open X and…" 0.4 s later, so an
installed app named in full no longer waits. And Chrome calls itself "Chrome" to accessibility, not
"Google Chrome": the first version read no tabs and closed none on a real Mac, with every test green.

**Reading what's open:** 13 apps and 7 Chrome tabs in 19 ms on the user's Mac (one run; at most 700 ms), while they
talk.

**Not measured:** whether the place shown beside the wave makes it feel faster (that takes people),
and how often the agent uses the list of places in daily use.

## The ideas, as researched

### 1. Start only what survives one more word

[RASSG](https://arxiv.org/abs/2610.14659) launches a tool once its argument is stable, then keeps
checking whether later words invalidate it. On its synthetic repair set, stale actions fell from
50% to 3.15%, with a delay of 3.68 s against 3.48 s for starting at once. On real or public speech
the gain was much smaller (57% stale on FDB-v3), so only the launch half is proposed here.

For Glide: the judge's "start" counts once it gives the same answer with one more word heard, or
the user goes quiet. No list of phrases, so it isn't a hand rule.

Replayed with the real judge (Haiku) on the logged early starts:

| logged start | held | still starts |
|---|---|---|
| "go back", really "go back to…" | **12** | 0 |
| every other start | 3 | 13 |

Of the 3 others held, two were cut short anyway ("scroll" of "scroll down", and a file's name); one ("keep looking") was a real loss. Limits: 28 of 51 turns could be replayed (in the
rest the early words aren't in the final text), one run, on final words rather than live ones. The
cost is the wait for one more word, still to be measured live.

Tried instead: telling the judge in its prompt that "go back" may go on. It still started on 2 of
6 phrasings, so the prompt alone isn't enough.

### 2. Give names to the recognizer that listens to them, and keep them current

`voice.rs` sends app names and commands once, when the recognizer is ready. On the real recording,
three runs of each recognizer (no hints, today's kind of hints, plus names from the screen):

| recognizer | effect of hints |
|---|---|
| SpeechTranscriber (the main one) | **none: the same transcript all three times** |
| DictationTranscriber (the early ear) | a sports site's name and "whisper" → "wisp" came out right |

Hints aren't free: in the dictation run "your intent" became "your content", and with the longer
list "Go back to wisp" lost its last word. The hint list was written by hand, knowing the recording.

[ScreenASR-Bench](https://arxiv.org/abs/2610.16260) measures the same idea on 2,002 cases: words
readable on screen are recalled 42.6% → 69.2% of the time by speech models given the screen.

For Glide: refresh the hints with window and tab titles, on-screen labels and recent places
(`setContext` can be called during a session), and when the early ear hears one of those names
where the main one heard something else, pass it on as another reading.

### 3. Tell the agent which places the user goes to

"Go to West", "just.com", "chest.conf" are Wisp and chess.com. Haiku was asked which place was
meant, on 13 misheard destinations from the log (labelled by hand), 22 right ones, and 8 made-up
places not on the list:

| given | misheard recovered | right kept | elsewhere kept |
|---|---|---|---|
| the other readings only (as today) | 1 of 13 | 21 of 22 | 7 of 8 |
| plus a list of the user's places | **7 of 13** | 21 of 22 | 5 of 8 |

Useful, not safe alone: it turned one ordinary word into an unrelated site, and refused two real places. So the list
goes to the agent as a hint beside the screen, never as a silent rewrite. Small sample, one run.

### 4. Prepare while listening, commit at the end

[Heartbeat Thinking](https://arxiv.org/abs/2610.26233) runs a thinker every 500 ms, at most two at
once, and never interrupts one: work cut off by each new word is work lost. Finished lookups go to
the answer; unfinished ones are dropped at the end of speech.
[Hiding Tool Latency](https://arxiv.org/abs/2610.07641) puts results fetched early straight in the
prompt: mean latency 6.69 → 6.17 s, a modest gain.

For Glide: read-only work for later parts (find the tab, read the page behind it) while the user
talks. Today's thinking ahead waits for a pause. Built so far: the open apps and tabs are read while
they talk and go with the request; the page behind a tab isn't read ahead.

### 5. Say what was understood, as it's understood

In a [CHI '26 study](https://arxiv.org/abs/2602.15569) (45 people, a car assistant) showing planned
steps and partial results made the same wait feel faster (dz = 1.01) and raised trust (0.38).
People wanted more of it at first and less once it proved reliable.

For Glide: the moment a part starts, show its destination by name ("→ Wisp"), so a mishearing is
caught before the click. No study was found that tests this *before* the user stops talking.

### 6. Replay what worked before (later)

[EchoPath](https://arxiv.org/abs/2609.16635) and [SkillDroid](https://arxiv.org/abs/2604.14872)
replay a task's recorded steps without the model; SkillDroid reports 2.4× the speed. In this log
only 69 of 547 requests (13%) were word-for-word repeats, mostly "close this tab", "scroll down"
and "open …". A few more local commands get most of that without a replay system.

## What rivals do

- **[Freefall](https://github.com/walidboulanouar/freefall)** starts a task from partial speech and
  sends the full request when the user finishes, as Glide does. It answers small yes/no questions
  with a decision model: five in 736 ms against 2,619 ms (its own single run).
- **[Open Voice Cursor](https://github.com/voice-cursor/open-voice-cursor)** runs each command as
  its line ends, up to six per screenshot, over one WebSocket: 912 ms median between clicks (its own
  test).
- **[kendrekaran/glide](https://github.com/kendrekaran/glide)** looks again after 150, 250 and
  500 ms when the screen hasn't changed, so a slow app isn't reported as unchanged.
- None of the five repositories searched gives its recognizer names from the screen.

## Not worth it now

- A speculative next-action model: [Speculative Actions](https://arxiv.org/abs/2510.04371) guesses
  right up to 55% of the time for up to 20% less latency, and a wrong click on a live Mac costs more.
- Speech-to-speech models: on [Full-Duplex-Bench-v3](https://arxiv.org/abs/2604.04847) none gets
  past 58.8% on self-corrections.
