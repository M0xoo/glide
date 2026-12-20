. "$(dirname "$0")/../lib.sh"; cd "$1"
printf "node_modules/\n.DS_Store\n" > .gitignore; g rm -r --cached node_modules .DS_Store; g add .gitignore; g commit -m "Ignore junk"
