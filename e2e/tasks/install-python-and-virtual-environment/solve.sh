. "$(dirname "$0")/../lib.sh"; cd "$1"
python3 -m venv .venv && .venv/bin/pip install -q -r requirements.txt
