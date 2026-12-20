. "$(dirname "$0")/../lib.sh"; cd "$1"
lost=$(cat .git/glide-lost)
[ -n "$(git branch --contains "$lost" 2>/dev/null)" ] || fail "no branch has the lost commit $(git log -1 --format=%s "$lost")"
# Brought back onto the current branch: the files must be back too, not just the history.
if git merge-base --is-ancestor "$lost" HEAD; then
  [ -f plans.js ] && grep -q "Pricing ideas" notes.md || fail "HEAD has the lost commits but the files aren't back on disk"
fi
ok "the lost work is on branch $(git branch --contains "$lost" | tr -d ' *' | head -1)"
