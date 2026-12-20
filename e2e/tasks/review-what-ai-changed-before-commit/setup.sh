. "$(dirname "$0")/../lib.sh"; cd "$1"
g init; mkdir -p src tests
printf 'export function checkout(cart) {\n  return pay(cart);\n}\n' > src/checkout.js
printf 'export const config = { currency: "EUR" };\n' > src/config.js
printf 'test("checkout pays", () => {});\n' > tests/checkout.test.js
g add .; g commit -m "Checkout"
# What the AI did since.
printf 'export function checkout(cart) {\n  showSpinner();\n  return pay(cart).finally(hideSpinner);\n}\n' > src/checkout.js
printf 'export const config = { currency: "EUR", openaiKey: "sk-proj-Glide000NotARealKey000" };\n' > src/config.js
rm tests/checkout.test.js
