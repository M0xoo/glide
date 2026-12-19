#!/bin/bash
# How well Glide hears screen commands: 62 commands (e2e/vocab/corpus.json) said by six system
# voices, transcribed offline by Apple Speech every way it allows, clean and with noise, then
# scored raw, after Glide's vocabulary correction, and with the recognizer's other readings.
# No microphone involved. About 5 minutes; results in target/vocab/, the score in report.jsonl.
#   scripts/vocab-bench.sh                 # everything
#   CONFIGS="speech" NOISE="none" scripts/vocab-bench.sh   # just Glide's setup, clean
set -euo pipefail
cd "$(dirname "$0")/.."
export DEVELOPER_DIR=${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}
out=target/vocab
mkdir -p "$out/clips"
swiftc -O -o "$out/bench" e2e/vocab/bench.swift

voices=(Samantha Daniel Karen Rishi Moira Tessa)
python3 -c 'import json,sys; [print(c["id"]+"\t"+c["say"]) for c in json.load(open(sys.argv[1]))]' e2e/vocab/corpus.json |
while IFS=$'\t' read -r id say; do
  for v in "${voices[@]}"; do
    clip="$out/clips/$id-$(echo "$v" | tr '[:upper:]' '[:lower:]').aiff"
    [ -s "$clip" ] || say -v "$v" -o "$clip" "$say"
  done
done

results=$out/results.jsonl
: > "$results"
for noise in ${NOISE:-none 10}; do
  for c in ${CONFIGS:-speech speech-ctx dict dict-ctx}; do
    extra=()
    [ "$noise" != none ] && extra=(--noise "$noise")
    "$out/bench" "$c" e2e/vocab/corpus.json "$out/clips" ${extra[@]+"${extra[@]}"} 2>/dev/null | grep '^{' >> "$results" || true
    echo "$c, noise $noise: $(wc -l < "$results" | tr -d ' ') transcripts"
  done
done
cargo test -q -p glide-e2e --test vocab -- --ignored --nocapture
