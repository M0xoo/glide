# Shared by the task fixtures: a quiet git with a fixed author, and checks that say why.
set -euo pipefail
export GIT_AUTHOR_NAME="Sam" GIT_AUTHOR_EMAIL="sam@example.com" GIT_COMMITTER_NAME="Sam" GIT_COMMITTER_EMAIL="sam@example.com"
g() { git -c init.defaultBranch=main -c advice.detachedHead=false "$@" >/dev/null 2>&1; }
fail() { echo "FAIL: $*"; exit 1; }
ok() { echo "ok: $*"; }
