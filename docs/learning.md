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
- Review, two rounds, every finding fixed with a failing test first: changes of mind learned as
  mishearings, the log's trim panicking inside a UTF-8 character, a typed correction overwriting
  hand edits, and a word corrected once spreading to its sound-alikes ("big" → "bug").

## Next (from the research, in order)

1. An English-variant setting, chosen by a one-time reading test (§3.3), and pause limits learned
   from where this user pauses mid-thought (§6).
2. A short user profile (aliases, preferences) in the cached part of the prompt (§5.2).
3. Per-user costs for the sounds an accent swaps (§4.2); names from Contacts and recent files (§4.3).
4. A custom language model, only if the log still shows accent misses (§3.4).
