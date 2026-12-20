#!/bin/bash
# Checks the checks, without Glide: each fixture must fail its check as set up, and pass it
# once the reference solution ran. Usage: e2e/tasks/selftest.sh [slug...]
cd "$(dirname "$0")"
slugs=("$@"); [ ${#slugs[@]} -eq 0 ] && slugs=($(ls -d */ | tr -d /))
bad=0
for t in "${slugs[@]}"; do
  [ -f "$t/solve.sh" ] || continue
  dir=$(mktemp -d "/tmp/glide-task-$t.XXXX")
  ./"$t"/setup.sh "$dir" >/dev/null; code=$?
  if [ $code -eq 2 ]; then echo "SKIP $t"; continue; fi
  [ $code -eq 0 ] || { echo "BROKEN $t: setup failed"; bad=1; continue; }
  if ./"$t"/check.sh "$dir" >/dev/null 2>&1; then echo "BROKEN $t: passes before anything was done"; bad=1; fi
  ./"$t"/solve.sh "$dir"
  if out=$(./"$t"/check.sh "$dir" 2>&1); then echo "OK $t: $out"; else echo "BROKEN $t: solved but $out"; bad=1; fi
  [ -x "$t/cleanup.sh" ] && ./"$t"/cleanup.sh "$dir"
  rm -rf -- "$dir"
done
exit $bad
