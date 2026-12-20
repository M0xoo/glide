. "$(dirname "$0")/../lib.sh"; cd "$1"
g branch rescue "$(git reflog --format=%H | sed -n 2p)"
