#!/usr/bin/env bash
# What moved upstream since our pins (docs/upstream.md): newer releases of rustdesk and rustdesk-server
# than scripts/bootstrap.sh takes, the webrtc fork's branch, and the last month's commits to read.
# Exits 1 when there is a newer release or the fork moved, so that the monthly job sends a mail.
# Read-only: git ls-remote and the public GitHub API (GH_TOKEN, optional, raises its rate limit).
set -euo pipefail
cd "$(dirname "$0")/.."
pin() { grep -oE "$1=[^ ]+" scripts/bootstrap.sh | head -1 | cut -d= -f2; }
moved=0

echo "## Upstream since our pins"
for r in "rustdesk $(pin RUSTDESK_TAG)" "rustdesk-server $(pin SERVER_TAG)"; do
  read -r repo tag <<<"$r"
  tags=$(git ls-remote --tags --refs "https://github.com/rustdesk/$repo" | grep -oE 'refs/tags/[0-9]+(\.[0-9]+)+$' | cut -d/ -f3)
  grep -qx "$tag" <<<"$tags" || { echo "error: the pinned tag $tag is not in rustdesk/$repo" >&2; exit 2; }
  newer=$(printf '%s\n' "$tags" | sort -V | sed "1,/^${tag//./\\.}\$/d" | paste -sd ' ' -)
  if [ -n "$newer" ]; then moved=1; fi
  echo "- **$repo** pinned $tag, newer releases: ${newer:-none} ([compare](https://github.com/rustdesk/$repo/compare/$tag...master))"
done

branch=rustdesk-patches-0.13
rev=$(grep -oE 'rustdesk-org/webrtc", rev = "[0-9a-f]{40}' apps/desktop/src-tauri/Cargo.toml | head -1 | grep -oE '[0-9a-f]{40}')
head=$(git ls-remote https://github.com/rustdesk-org/webrtc "refs/heads/$branch" | cut -f1)
[ -n "$head" ] || { echo "error: rustdesk-org/webrtc has no branch $branch any more" >&2; exit 2; }
if [ "$rev" != "$head" ]; then moved=1; fi
echo "- **webrtc fork** pinned ${rev:0:8}, $branch is at ${head:0:8} ([compare](https://github.com/rustdesk-org/webrtc/compare/$rev...$head))"

since=$(date -u -d '32 days ago' +%Y-%m-%dT%H:%M:%SZ)
for repo in rustdesk/rustdesk rustdesk/rustdesk-server rustdesk/hbb_common; do
  printf '\n### %s, last month\n\n' "$repo"
  # shortcut: the newest 100 commits, page through them when a month has more.
  curl -fsSL ${GH_TOKEN:+-H "Authorization: Bearer $GH_TOKEN"} "https://api.github.com/repos/$repo/commits?since=$since&per_page=100" |
    jq -r '.[] | "- `\(.sha[0:8])` \(.commit.message | split("\n")[0] | gsub("[<>@]"; ""))"'
done
exit $moved
