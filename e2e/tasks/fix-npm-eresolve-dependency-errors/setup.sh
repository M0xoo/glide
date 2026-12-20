. "$(dirname "$0")/../lib.sh"; cd "$1"
g init
cat > package.json <<'J'
{"name":"shop","version":"1.0.0","private":true,"scripts":{"build":"node -e \"require('react');require('@testing-library/react');console.log('built')\""},"dependencies":{"react":"^19.0.0","react-dom":"^19.0.0"},"devDependencies":{"@testing-library/react":"14.3.1"}}
J
printf 'node_modules\n' > .gitignore; g add .; g commit -m "Start"
