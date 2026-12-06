#!/bin/sh
# Your own private browser version: the image from web/Containerfile with your copy of the game inside, so that the
# page opens it straight away, run on this computer only.
#
#   web/container.sh /path/to/your/copy.iso       (a CD image: .iso, .dmg or .bin)
#
# then open http://localhost:7417 (PORT=... for another port). The image holds the game: keep it on this computer,
# never push it to a registry. The page is served to this computer alone (127.0.0.1), not to the network.
# podman by default; ENGINE=docker for docker.
set -eu
game=${1:?"usage: $0 /path/to/your/copy.iso"}
engine=${ENGINE:-podman}
port=${PORT:-7417}
[ -f "$game" ] || { echo "no such file: $game" >&2; exit 1; }
cd "$(dirname "$0")/.."

"$engine" build -f web/Containerfile -t trilogy-web .

# The game goes in through a build folder of its own, outside the repository.
context=$(mktemp -d)
trap 'rm -rf "$context"' EXIT
cp "$game" "$context/game"
printf 'FROM trilogy-web\nCOPY game /usr/share/nginx/html/data/game\n' > "$context/Containerfile"
"$engine" build -t trilogy-web-private "$context"

"$engine" rm -f trilogy-web-private >/dev/null 2>&1 || true
"$engine" run -d --name trilogy-web-private -p "127.0.0.1:$port:80" trilogy-web-private >/dev/null
echo "running: http://localhost:$port   (stop: $engine stop trilogy-web-private)"
