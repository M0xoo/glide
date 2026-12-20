# Stops only what this task started: the stray server and servers running from this folder.
cd "$1" || exit 0
kill "$(cat .glide-stray 2>/dev/null)" 2>/dev/null
here=$(pwd -P)
for p in $(lsof -nP -tiTCP:3000 -sTCP:LISTEN 2>/dev/null); do
  cwd=$(lsof -a -p "$p" -d cwd -Fn 2>/dev/null | sed -n 's/^n//p')
  case "$cwd" in "$here"*) kill "$p";; esac
done
exit 0
