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

## Hear the person, not the room

A TV across the room is not the Mac's audio, so echo cancellation can't remove it. Glide sent its
lines ("Maybe now's not the best time, Detective.") to the agent. What tells the two apart is how
much of the audio behind the words is loud (above 0.012 RMS), measured over the words themselves
(each word's audio time from the recognizer), not their whole range, which runs back over
whatever came before:

| Source | Share loud | Peak |
|---|---|---|
| The user at the Mac, normal and leaning back, also over a playing video | 0.54–0.85 (0.48 before the word-span fix) | 0.03–0.13 |
| A TV across the room, 19+ segments | 0.00–0.32 | ≤ 0.029 |

Rule (glide-engine `NEAR`, `NEAR_PEAK`): hands-free, words are the user's if at least 40% of their
audio is loud, or they peak at 0.05 or more. Overheard words never show, never hold Glide's next
action and never go to the agent. Sound with no words of the user's holds an action at most
1.5 s. Push-to-talk is never filtered.

That rule judges a whole recognized segment, and fails when the TV is close to the person in time.
In a fixed rig (`room_mix` in the e2e fixtures: the person at a normal level, a TV 10 dB down with
a room's echo, before, after and under the person's words):

- A lone TV word after the person ("that's") was loud 42% of its short span: over the bar.
- A TV phrase running into the person's first word ("up to the… Open Safari") shared that word's peak.
- The TV's sound crossed 0.012 RMS every few hundred ms, so the person's turn stayed open until
  the TV paused: the request went to the agent 5.1 s after they stopped.

Word by word, the two never overlap: the person's words peak 0.044–0.072, the TV's 0.006–0.016
(at most 0.22 of the person's). The person leaning back is 0.35 of their normal peak. So, hands-free
(glide-engine `FAR_SHARE`, `near_part`):

- each settled word carries its own peak (the helper's `words`). Words under 0.25 of the person's
  recent peak are someone else's, at either end of a segment; a segment with none left is dropped,
  as is a stray little word left over ("the"). Words in the middle of the person's are never dropped;
- the person's peak is learned from their words (hands-free only), fades with a 20 s half-life so
  they can move away, and is capped at 0.1 (the loudest normal voice measured) so one shout doesn't
  make their normal voice far;
- sound counts as the person still talking only at 0.25 of their peak or more.

Result (`scripts/e2e.sh app`, the whole app with the agent stubbed): the request goes out alone and
exact in all three cases, 0.85–0.89 s after the person stops with the TV before or under them, and
1.55 s (was 5.1 s) with the TV talking on after them. Since the early send (see
[speed.md](speed.md)), 0.05–0.10 s in all three.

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

- Partial results arrive about once a second, so the first live word shows ~0.9 s after speech starts.
- One real recording may have lost its first word ("Open"): watch for clipped starts.
