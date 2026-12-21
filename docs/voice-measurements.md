# Voice: measurements and decisions

What Glide's voice input does was decided from measurements on a real Mac (MacBook Pro,
built-in mic and speakers, output at 70%, a TV talking across the room), taken with
`scripts/e2e.sh` and `e2e/tests/calibrate.rs`. Re-run them after any change to the voice path;
results land in `target/e2e/report.jsonl`.

## Hear the person, not the Mac

Without echo cancellation, a video playing on the Mac was transcribed word for word and, hands-free,
sent to the agent as a request. With Apple's voice processing on the mic input:

| Played from the speakers | Echo cancellation off | On |
|---|---|---|
| A video's speech | transcribed in full, 56–60 level reports "loud" | nothing taken as the user's, 0–1 loud |
| Music with a voice | transcribed in full, 48 loud | nothing taken as the user's, 0–4 loud |

The recognizer can still make out a few words in the faint echo left over (peaks around 0.004);
the near-field rule below drops them.

## Hear the person, not the room (removed)

Glide used to drop words that sounded like a TV across the room: hands-free, a recognized segment
loud under 40% of its audio with a peak under 0.05 (`NEAR`, `NEAR_PEAK`), or words under 0.25 of
the person's recent peak at either end of a segment (`FAR_SHARE`, `near_part`); quieter sound
didn't keep their turn open. It was measured on synthetic voices (`say`) at an even level.

A real user at a MacBook (2026-12-19, built-in mic, nobody else in the room) talks far less
evenly: the last word of a sentence came out loud 0.21 of its audio with a peak of 0.036
(" profile."), quietly said words peaked at 0.006–0.016 ("is", "to", "want"), the same as the TV.
In two minutes, 10 of 109 recognized segments were dropped whole and 4 more cut at an end: "Go to
my profile" went to the agent as "Go to my", "Remove, please type…" as "please type…". Losing the
user's own words is far worse than now and then hearing a TV, so every word recognized is theirs
now (echo cancellation still keeps the Mac's own audio out).

Sound counts as the user talking above 0.006 RMS (was 0.012): through voice processing, silence
is 0.0002–0.0006 and their quiet words start around 0.006. New words recognized count as talking
too, however softly said. e2e `a_softly_said_ending_reaches_the_agent` (the end of a request
16 dB down) fails on the old rule (sent "Remove the content and write." alone, before they were
done) and passes now.

## Which recognizer

Both of Apple's on-device recognizers, same cases, two runs each (`GLIDE_VOICE_MODEL=dictation`
switches):

| | SpeechTranscriber (used) | DictationTranscriber |
|---|---|---|
| First live word after speech starts | 908 ms (1419 ms over a video) | 702–714 ms |
| Speech end → final text | 1085–1595 ms | 1580–1723 ms |
| Speech end → request sent to the agent | **1109–1121 ms** | 1454–1475 ms |
| Word error rate on the test sentence | 0.22 | 0.22 |
| Punctuation | yes | none |

SpeechTranscriber gets the request to the agent about 350 ms sooner, and its punctuation lets a
finished sentence end the turn sooner. Live words show later because it reports partial results
about once a second.

## App names

Both recognizers write "TextEdit" as "text, edit", even with the installed apps' names given as
hints. Glide joins split app names back before sending (`glide_core::join_names`): the request
case went from a word error rate of 0.22 to 0.0, at the same speed (1101–1127 ms from speech end
to the agent).

## Open

- SpeechTranscriber's partial results arrive every 960 ms. What may start early goes by a second,
  quicker recognizer (docs/chunking.md); the words shown in the panel still come from the first.
- One real recording may have lost its first word ("Open"): watch for clipped starts.
