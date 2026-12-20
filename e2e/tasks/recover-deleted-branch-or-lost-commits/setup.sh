. "$(dirname "$0")/../lib.sh"; cd "$1"
g init
printf '# Notes\n' > notes.md; g add .; g commit -m "Start notes"
printf '# Notes\n\n## Pricing ideas\nCharge per seat, 9 dollars.\n' > notes.md; g commit -am "Pricing ideas"
printf 'export const plans = ["solo", "team"];\n' > plans.js; g add .; g commit -m "Add plans"
git rev-parse HEAD > .git/glide-lost
g reset --hard HEAD~2
