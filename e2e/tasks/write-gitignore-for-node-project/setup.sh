. "$(dirname "$0")/../lib.sh"; cd "$1"
g init
printf '{"name":"site","version":"1.0.0","scripts":{"start":"node index.js"}}\n' > package.json
printf 'console.log("site")\n' > index.js
mkdir -p node_modules/left-pad && printf 'module.exports = s => s\n' > node_modules/left-pad/index.js
printf '{"name":"left-pad"}\n' > node_modules/left-pad/package.json
printf 'junk' > .DS_Store
g add -A; g commit -m "First version"
