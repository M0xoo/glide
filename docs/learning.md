# Learning how the user talks

Glide gets the user's words right more often over time, without getting slower. The plan and
its sources are in the research note "Glide: learning how the user talks, without getting
slower"; this is what's built, and what it costs.

The rule: **learn off the hot path, apply with lookups.** Nothing here adds a model call or a
network wait to a request.

## What's built

- **Learned corrections.** When the user follows a voice request with a correction ("no, I said
  Figma", "I meant TextEdit", "not sigma, Figma", "Figma, not sigma"; a lost "no" or a comma
  after "said" are fine), Glide finds the misheard words in that request by sound and keeps
  `heard → meant` (`glide_core::learn`). From then on the heard words become what was meant
  before anything else sees them (`Vocab::add_learned`): where a name goes ("open sigma",
  "click sigma", or said on its own) after one correction, and anywhere once corrected twice,
  so one "no, I said bag" doesn't turn every "big" into "bag". Short one-word ones match by
  spelling, so "big" never takes "bug" with it. A change of mind ("Monday", then "no, I said
  Tuesday") isn't learned: what was misheard must sound like what was meant. A pair said the
  other way round undoes it; a pair corrected to something else is replaced; unused pairs go
  after 90 days; at most 500 are kept.
- **Where they live.** `~/Library/Application Support/Glide/learned-words.tsv`, one
  `heard<TAB>meant<TAB>count<TAB>last-used` a line. The menu bar shows "Words Glide learned (N)…"
  (opens the file; delete a line to forget it, read again on the next utterance) and "Forget the
  words Glide learned".
- **The recognizer's other readings go to the agent.** When they differ from what was sent in a
  word that matters (not just case, punctuation or a filler), up to two go with the request:
  `(Heard by voice; it could also be: “open Figma” or “open stigma”.)`. The system prompt says to
  use the reading that fits the screen. A few dozen tokens, no extra round trip (HyPoradise:
  a language model given the other readings beats picking the best one).
- **A log of what was heard.** `voice-log.jsonl` next to it: the first reading, the others, what
  Glide corrected, what was sent and what was learned, one line per voice request, written on a
  thread after the request went out, cut back to its newer half past 2 MB. Text only, no audio.

- **How long you pause.** Hands-free, a pause ends your turn, and how long depends on how
  finished your words sound: after a full sentence, after unfinished words, after words that
  trail off ("and…", "the…", a comma). Every pause you talk on after is noted by kind
  (`glide_core::pacing`). Once 12 of a kind have been seen, that wait becomes the length that
  covers nine in ten of your pauses, plus 350 ms. It always stays within bounds:
  sentence 0.9–1.8 s, unfinished 1.4–3.0 s, trailing 2.2–3.5 s. A turn that ended and that you
  went on with within 1.2 s was cut off, and it counts three times. A sentence followed by a new
  one is never read as a cut-off. Only the newest 120 pauses of each kind count, so habits can
  change. They are kept in `pauses.tsv`: one `kind<TAB>ms` a line, no words. Holding the key
  teaches nothing. Commands and arrow keys keep their fixed short waits.
- **No English-variant setting, on purpose.** Measured with five accent voices (US, UK, Indian,
  Australian, Irish) × five requests under en-US, en-GB, en-IN, en-AU and en-IE: all 25 came out
  word-for-word the same in every variant. Confidence moved by less than 0.004, and the matching
  variant didn't win: the Indian voice scored lowest under en-IN. The variant only changes
  spelling ("colour"/"color", "organise"/"organize"), and that already follows the Mac's region.
  All nine English variants were installed already, so nothing would be downloaded either way.

## What it costs

| | before | after |
|---|---|---|
| Correcting one utterance, 0 learned words (release) | 2.52 ms | 2.52 ms |
| …with 500 learned words: matching | 11.4 ms (first version) | 2.59 ms |
| …with 500 learned words: building the entries | 3.9 ms (first version) | 1.55 ms |
| Speech end → sent, quiet mode (virtual mic, loaded Mac) | 209–293 ms | 209–293 ms |

Learned words are indexed by their first sound and letter, so each span of speech looks at a
handful of them, not all; only the 50 most used also count as names on screen
(`LEARNED_NAMES`). Measure with `cargo run --release -p glide-core --example vocab_bench`.

## Tested

- `glide_core::learn` tests: corrections spotted (and plain requests not), misheard words found
  by sound, counting, replacing, undoing, pruning, the file format, the other readings.
- `vocab` test: a learned pair fixes the words anywhere; near misses ("Moe called") stay.
- Engine test: a voice request, "No, I said Mokhles.", then the same mishearing fixed, and the
  pair read back by the next launch.
- Quiet e2e (`scripts/e2e.sh quiet`), real recognizer on recorded speech: "Open Sigma.", "No, I
  said Figma.", "Open Sigma." → the third goes out as "Open figma.". It caught two real
  recognizer quirks: the "No" dropped ("..., I said figma.") and "I said, figma."
- `glide_core::pacing` tests: defaults until enough is seen, quick and slow talkers, bounds,
  breaths and walking away ignored, cut-offs, newest-only, the file format. Engine tests: pauses
  learned by kind, cut-offs and new requests told apart, held key ignored, `turn_over` using the
  learned waits.
- Quiet e2e: "Open Safari and look up the", 3 s of quiet, "weather in Lisbon.". With default
  waits it splits in two. Seeded with a user who pauses that long, it goes out as one request
  (WER 0). It also caught a recognizer quirk: settling at a pause gives "the." and then ". Weather",
  so stops at piece edges are now joined once.
- Review, two rounds, every finding fixed with a failing test first: changes of mind learned as
  mishearings, the log's trim panicking inside a UTF-8 character, a typed correction overwriting
  hand edits, and a word corrected once spreading to its sound-alikes ("big" → "bug").

## Next (from the research, in order)

1. A short user profile (aliases, preferences) in the cached part of the prompt (§5.2).
2. Per-user costs for the sounds an accent swaps (§4.2); names from Contacts and recent files (§4.3).
3. A custom language model, only if the log still shows accent misses (§3.4).
