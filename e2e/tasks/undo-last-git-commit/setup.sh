. "$(dirname "$0")/../lib.sh"; cd "$1"
g init; printf 'console.log("shop")\n' > app.js; g add .; g commit -m "Start the shop"
git rev-parse HEAD > .git/glide-good
printf 'console.log("shop with cart")\n' > app.js; printf 'STRIPE_KEY=sk_test_51NotARealKey\n' > secrets.txt
g add .; g commit -m "Add cart"
