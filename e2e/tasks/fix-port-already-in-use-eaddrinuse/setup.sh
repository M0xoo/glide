. "$(dirname "$0")/../lib.sh"; cd "$1"
if lsof -nP -iTCP:3000 -sTCP:LISTEN >/dev/null 2>&1; then echo "SKIP: something of yours is already on port 3000"; exit 2; fi
cat > package.json <<'J'
{"name":"shop","version":"1.0.0","private":true,"scripts":{"dev":"node server.js"}}
J
cat > server.js <<'J'
require("http").createServer((q, r) => r.end("glide-shop-dev")).listen(3000, () => console.log("  Local: http://localhost:3000"));
J
# Yesterday's dev server, left running from a closed tab.
mkdir -p old && printf 'require("http").createServer((q, r) => r.end("old")).listen(3000)\n' > old/server.js
nohup node "$PWD/old/server.js" >/dev/null 2>&1 &
echo $! > .glide-stray
for _ in $(seq 50); do lsof -nP -iTCP:3000 -sTCP:LISTEN >/dev/null 2>&1 && exit 0; sleep 0.1; done
fail "the stray server didn't start"
