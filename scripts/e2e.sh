#!/bin/bash
# End-to-end tests on this Mac: the real mic and speakers, the real Glide.app.
#   scripts/e2e.sh                 every case
#   scripts/e2e.sh voice           only the speech helper cases (no app)
#   scripts/e2e.sh app <filter>    app cases matching <filter>
#   scripts/e2e.sh update          updating from the menu (GitHub, System Events: needs Accessibility)
#   scripts/e2e.sh agent           real tasks on screen with the real agent (uses Claude; hands off the mouse)
#   scripts/e2e.sh game            2048 by voice, to the end (real agent, Chrome profile of its own; ~20 min)
#   scripts/e2e.sh tasks           real developer chores from vovy.ai/tasks in scratch folders, checked on disk (GLIDE_TASKS=a,b)
#   scripts/e2e.sh watch           the watch tool: a YouTube video summarized, a button clicked when it shows (~5 min)
# Without this Mac's screen, mouse, keyboard, mic or speakers (fine while someone uses it):
#   scripts/e2e.sh sim             the agent cases on a simulated Mac (real agent; ~2 min, ~$0.2)
#   scripts/e2e.sh quiet           the app's voice cases with a virtual mic (speaker cases skipped)
# Needs Glide's Microphone permission for the certificate Glide is signed with (the
# "Glide Local Signing" one, or GLIDE_SIGN_IDENTITY). The tests set the output volume to 70%,
# quit and restart Glide, and put things back afterwards. Results: target/e2e/report.jsonl.
set -euo pipefail
cd "$(dirname "$0")/.."
export DEVELOPER_DIR="${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}"
suite="${1:-all}"; filter="${2:-}"
start=$(date +%s)

cargo build -q -p glide-voice
if [ "$suite" = sim ]; then
  rm -f target/sim/report.jsonl
  cargo test -q -p glide-sim --test agent -- --ignored --test-threads=1 $filter
  exec python3 - <<'PY'
import json
for l in open("target/sim/report.jsonl"):
    r = json.loads(l); m = r["m"]
    print(f"{'PASS' if r['passed'] else 'FAIL'}  {r['case']:11} {m.get('total_ms')} ms  {m.get('steps')} steps  model {m.get('think_ms')} ms  Glide {m.get('tool_ms')} ms  ${m.get('cost_usd')}")
PY
fi
if [ "$suite" = quiet ]; then export GLIDE_E2E_QUIET=1; suite=app; fi
if [ "$suite" != voice ] && [ -z "${GLIDE_E2E_QUIET:-}" ]; then
  identity="${GLIDE_SIGN_IDENTITY:-$(security find-identity -p codesigning | awk -F'"' '/Glide Local Signing/ {split($0,a," "); print a[2]; exit}')}"
  GLIDE_SIGN_IDENTITY="$identity" scripts/bundle.sh debug >/dev/null
fi

tests=(); case "$suite" in voice) tests=(--test voice);; app) tests=(--test app);; update) tests=(--test update);; agent) tests=(--test agent);; game) tests=(--test game);; watch) tests=(--test watch);; tasks) tests=(--test tasks);; *) tests=(--test voice --test app --test update --test agent);; esac
set +e
cargo test -q --no-fail-fast -p glide-e2e "${tests[@]}" -- --ignored --test-threads=1 $filter
status=$?
set -e

python3 - "$start" <<'PY'
import json, sys
start = int(sys.argv[1]); rows = []
for line in open("target/e2e/report.jsonl"):
    r = json.loads(line)
    if r["at"] >= start: rows.append(r)
keys = ["check", "click_after_shown_ms", "seen_after_shown_ms", "script_after_seen_ms", "watched_s", "frames_per_min", "reads_per_min", "scenes_per_min", "pictures", "phrases", "audio", "ocr_ms_per_read", "timeline_chars", "result_tokens", "timeline_tokens_per_min_est", "naive_tokens_per_min", "screenshots", "topics", "arrows", "keep_going_first_action_ms", "moves", "questions", "secs", "turns", "cost_usd", "reply", "accepted", "wer", "leaked_words", "loud_reports", "max_level", "onset_ms", "first_word_ms", "dropped_partials", "speech_end_to_final_ms", "end_of_speech_to_sent_ms", "heard", "sent"]
for r in rows:
    m = r["m"]; bits = []
    for k in keys:
        if k in m and m[k] not in (None, [], ""):
            v = m[k]
            if isinstance(v, float): v = round(v, 3)
            if isinstance(v, str) and len(v) > 70: v = v[:67] + "..."
            bits.append(f"{k}={v}")
    print(("PASS " if r["passed"] else "FAIL ") + r["case"] + "\n       " + "  ".join(bits))
PY
exit $status
