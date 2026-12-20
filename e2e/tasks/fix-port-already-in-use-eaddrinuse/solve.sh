. "$(dirname "$0")/../lib.sh"; cd "$1"
kill "$(cat .glide-stray)"; sleep 0.3; nohup npm run dev >/dev/null 2>&1 & sleep 1.5
