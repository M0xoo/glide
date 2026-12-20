. "$(dirname "$0")/../lib.sh"; cd "$1"
g init
printf 'const title = "Hello";\nconst footer = "Bye";\nconsole.log(title, footer);\n' > app.js; g add .; g commit -m "Start"
g switch -c footer
printf 'const title = "Hi";\nconst footer = "See you soon";\nconsole.log(title, footer);\n' > app.js; g commit -am "New title and footer"
g switch main
printf 'const title = "Hello there";\nconst footer = "Bye";\nconsole.log(title, footer);\n' > app.js; g commit -am "Friendlier title"
git merge footer >/dev/null 2>&1 || true
