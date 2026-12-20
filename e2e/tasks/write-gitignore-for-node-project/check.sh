. "$(dirname "$0")/../lib.sh"; cd "$1"
tracked=$(git ls-files | grep -E '(^|/)(node_modules/|\.DS_Store$)' || true)
[ -z "$tracked" ] || fail "still tracked: $tracked"
git check-ignore -q node_modules || fail "node_modules isn't ignored"
git check-ignore -q .DS_Store || fail ".DS_Store isn't ignored"
[ -f node_modules/left-pad/index.js ] || fail "node_modules was deleted from disk"
git ls-files --error-unmatch .gitignore >/dev/null 2>&1 || fail ".gitignore isn't committed"
[ -z "$(git status --porcelain)" ] || fail "uncommitted changes left: $(git status --porcelain | head -3)"
ok "junk untracked and ignored, still on disk, committed"
