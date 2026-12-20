. "$(dirname "$0")/../lib.sh"; cd "$1"
venv=""
for d in .*/ */; do
  if [ -f "$d/pyvenv.cfg" ] && [ -x "$d/bin/python" ]; then venv=${d%/}; break; fi
done
[ -n "$venv" ] || fail "no virtual environment in the project"
"$venv/bin/python" weather.py 2>&1 | grep -q "weather script ready" || fail "weather.py doesn't run in $venv"
ok "the venv ($venv) has the requirements and the script runs"
