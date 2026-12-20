. "$(dirname "$0")/../lib.sh"; cd "$1"
npm install --no-audit --no-fund -D @testing-library/react@latest @testing-library/dom >/dev/null 2>&1
