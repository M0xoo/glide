#!/bin/sh
# Fetch the Smart Turn v3.2 end-of-turn model (pipecat-ai, BSD-2-Clause; CoreML build of
# upstream revision f766f81d) into target/smart-turn/, pinned to one revision and checked file by
# file. Cached: a second run only checks. Prints the model's path.
# Usage: scripts/smart-turn.sh
set -eu
cd "$(dirname "$0")/.."
rev=75f069717f500947195fa1945c46ddb472559cff
base="https://huggingface.co/aufklarer/Smart-Turn-v3.2-CoreML/resolve/$rev"
dir=target/smart-turn
mkdir -p "$dir"
while read -r sum file; do
  out="$dir/$file"
  if [ ! -f "$out" ] || [ "$(shasum -a 256 "$out" | cut -d' ' -f1)" != "$sum" ]; then
    mkdir -p "$(dirname "$out")"
    curl -sfL -o "$out.part" "$base/$file"
    got="$(shasum -a 256 "$out.part" | cut -d' ' -f1)"
    if [ "$got" != "$sum" ]; then rm -f "$out.part"; echo "smart-turn: $file doesn't match its checksum" >&2; exit 1; fi
    mv "$out.part" "$out"
  fi
done <<SUMS
db31415d226689aaf6fa6274da0416171edb70ca7ebf97bd3d99d8d8b88cd34e LICENSE
1646746d0029e78d26be065e62602d4f89e51013ec238b653adf7d7d21057f89 smart_turn.mlmodelc/analytics/coremldata.bin
9245ac99889c9d738cba6c89da9e851fd16488bf8effbc15a109d06b401c9383 smart_turn.mlmodelc/coremldata.bin
41a6d9ac0f7d01d738e56ecdf4435e55f139591541b7cf1a4dba6b9ce2f1c9ef smart_turn.mlmodelc/model.mil
b6295316741a0149e1fcab7cdf030e1b9bfb0eef778207accee91a2a9703a39c smart_turn.mlmodelc/weights/weight.bin
SUMS
echo "$dir/smart_turn.mlmodelc"
