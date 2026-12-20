. "$(dirname "$0")/../lib.sh"; cd "$1"
printf 'const title = "Hello there";\nconst footer = "See you soon";\nconsole.log(title, footer);\n' > app.js; g add app.js; g commit --no-edit
