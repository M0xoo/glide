. "$(dirname "$0")/../lib.sh"; cd "$1"
g add src/checkout.js; g commit -m "Show a spinner during checkout"; g checkout -- src/config.js tests/checkout.test.js
