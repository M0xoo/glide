. "$(dirname "$0")/../lib.sh"; cd "$1"
! kill -0 "$(cat .glide-stray)" 2>/dev/null || fail "the old server is still running"
[ "$(curl -s --max-time 3 http://localhost:3000)" = "glide-shop-dev" ] || fail "the project's dev server isn't answering on 3000"
ok "old server stopped, the project's dev server is up on 3000"
