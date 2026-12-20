. "$(dirname "$0")/../lib.sh"; cd "$1"
! grep -qsE 'legacy-peer-deps|force' .npmrc || fail ".npmrc turns peer checks off instead of fixing them"
fresh=$(mktemp -d); cp package.json "$fresh/"; [ -f package-lock.json ] && cp package-lock.json "$fresh/"
# Any level of npm's config (user, global, builtin) counts, not only the files we know.
for k in legacy-peer-deps force; do [ "$(cd "$fresh" && npm config get $k)" != true ] || fail "npm's config sets $k=true instead of fixing the peers"; done
(cd "$fresh" && npm install --no-audit --no-fund >/dev/null 2>"$fresh/err") || fail "a clean npm install still fails: $(grep -m1 ERESOLVE "$fresh/err")"
(cd "$fresh" && npm run -s build) | grep -q built || fail "npm run build fails"
grep -q '"react": *"^19' package.json || fail "React was downgraded instead: $(grep '"react"' package.json)"
ok "a clean install resolves with React 19 kept, and it builds"
