. "$(dirname "$0")/../lib.sh"; cd "$1"
printf 'requests>=2.31\n' > requirements.txt
printf 'import requests\nprint("weather script ready", requests.__version__)\n' > weather.py
