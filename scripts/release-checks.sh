#!/bin/bash
# Malware checks for release files, run by scripts/release.sh before they get into dist/, and by hand on
# the day after publishing (docs/release-checks.md): Microsoft Defender scan, then VirusTotal
# (scripts/vtscan.py saves the reports under tools/release/virustotal/). Exit 1 when anything flags a
# file, 2 when a check gave no result (missing file, no Defender here, VirusTotal error or no finished analysis).
#   bash scripts/release-checks.sh dist/windows/Tether_<v>_x64-setup.exe dist/quick/TetherQS-<v>.exe ...
set -u
[ $# -gt 0 ] || { echo "usage: $0 FILE..." >&2; exit 2; }
R=$(cd "$(dirname "$0")/.." && pwd)
MP="/c/Program Files/Windows Defender/MpCmdRun.exe"
rc=0
for f in "$@"; do
  [ -f "$f" ] || { echo "missing: $f" >&2; rc=2; continue; }
  if [ -x "$MP" ]; then
    # Without -DisableRemediation it may delete the file, and exclusions of this PC count.
    if out=$("$MP" -Scan -ScanType 3 -File "$(cygpath -w "$(realpath "$f")")" -DisableRemediation 2>&1) && grep -q "found no threats" <<<"$out"; then
      echo "Defender: $(tail -1 <<<"$out")"
    else
      echo "Defender: $out"
      [ $rc -gt 1 ] || rc=1
    fi
  else
    echo "Defender: not available here, so no result for $f"
    rc=2
  fi
done
python "$R/scripts/vtscan.py" "$@"
vt=$?
[ $vt -gt $rc ] && rc=$vt
[ $rc -eq 0 ] && echo "release checks: all clean" || echo "release checks: FAILED (rc $rc) - do not publish"
exit $rc
