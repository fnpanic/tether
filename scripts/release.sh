#!/bin/bash
# From "built" to "may be published": writes down the six files a person installs, scans them and puts
# them into dist/, which Tether Manage publishes from. A file that is flagged never gets there; run this
# again with the same files, later. Never build again for a verdict (docs/release-checks.md).
#   bash scripts/release.sh <folder>    in Git Bash on Windows; the built and signed files, in any subfolder
# Exit 1 when something is refused or flagged, 2 when a check gave no result.
set -euo pipefail
[ $# = 1 ] || { echo "usage: $0 <folder>" >&2; exit 2; }
R=$(cd "$(dirname "$0")/.." && pwd)
sums=$(node "$R/scripts/release-files.mjs" record "$1")
files=()
while IFS= read -r line; do files+=("${line:66}"); done <<<"$sums"
rc=0
bash "$R/scripts/release-checks.sh" "${files[@]}" || rc=$?
if [ $rc != 0 ]; then
  echo "Nothing was copied to dist. Do not build again: run this again with the same files." >&2
  exit $rc
fi
node "$R/scripts/release-files.mjs" release <<<"$sums"
cat <<'EOF'
All six files passed and are in dist. Scan them again tomorrow (docs/release-checks.md).
Next (docs/updates.md, "Release procedure"):
  1. Commit tools/release/ (builds.txt and the VirusTotal reports).
  2. Test the files from dist on one machine.
  3. Update the relays, then publish in Tether Manage from dist.
EOF
