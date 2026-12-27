#!/usr/bin/env bash
# Tether's own core files (patches/<name>/) in bootstrap.sh and make-patches.sh, with small made-up
# upstream repositories instead of RustDesk. Needs only Git, no network.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
export GIT_CONFIG_GLOBAL="$tmp/gitconfig" GIT_CONFIG_NOSYSTEM=1
git config --global user.name test; git config --global user.email test@example.com
git config --global core.autocrlf false
fail() { echo "FAIL: $*" >&2; [ ! -f "$tmp/out" ] || cat "$tmp/out" >&2; exit 1; }

p=$tmp/tether core=vendor/rustdesk relay=vendor/rustdesk-server
mkdir -p "$p/scripts" "$p/patches" "$p/server/patched"; echo x >"$p/server/patched/x"
cp "$here/../.gitattributes" "$here/../.gitignore" "$p/"; cp "$here/make-patches.sh" "$p/scripts/"
cd "$p"
# The inner repositories first: the outer ones hold them as submodules.
for d in $core/libs/hbb_common $core $relay/libs/hbb_common $relay; do
  mkdir -p $d/src; printf 'one\ntwo\n' >$d/src/lib.rs; printf '/target\nbin\nsrc/version.rs\n' >$d/.gitignore
  [ $d != $relay ] || touch $d/Cargo.toml $d/Cargo.lock
  git -C $d init -q; git -C $d add -A 2>/dev/null; git -C $d commit -qm upstream
done
pin() { git -C "$1" rev-parse HEAD; }
sed -E "s/^(RUSTDESK_TAG=.* RUSTDESK_COMMIT=).*/\1$(pin $core)/; s/^(SERVER_TAG=.* SERVER_COMMIT=).*/\1$(pin $relay)/" "$here/bootstrap.sh" >scripts/bootstrap.sh
git init -q; git add -A; git commit -qm start
boot() { bash scripts/bootstrap.sh >"$tmp/out" 2>&1; }
make() { bash scripts/make-patches.sh >"$tmp/out" 2>&1; }

# New files arrive without a list, also those upstream's .gitignore hides; generated ones do not.
mkdir -p $core/src/new $core/target $relay/src/bin
echo mine >$core/src/new/mine.rs; echo gen >$core/src/version.rs; echo built >$core/target/x
echo tool >$relay/src/bin/tool.rs; echo shared >$core/libs/hbb_common/src/shared.rs; echo three >>$core/src/lib.rs
make || fail "make-patches.sh"
got=$(find patches -type f | LC_ALL=C sort | tr '\n' ' ')
want="patches/hbb_common.patch patches/hbb_common/src/shared.rs patches/rustdesk-server-hbb_common.patch patches/rustdesk-server.patch patches/rustdesk-server/src/bin/tool.rs patches/rustdesk.patch patches/rustdesk/src/new/mine.rs "
[ "$got" = "$want" ] || fail "patches/ holds: $got"
! grep -q mine patches/rustdesk.patch || fail "a new file is in the patch too"
git add -A; git commit -qm patches
make || fail "make-patches.sh, second run"
[ -z "$(git status --porcelain)" ] || fail "a second run changes something: $(git status --porcelain)"

# bootstrap.sh cannot apply an empty patch: every tree has a change from here on.
for d in $core/libs/hbb_common $relay $relay/libs/hbb_common; do echo three >>$d/src/lib.rs; done
make || fail "make-patches.sh, third run"
git add -A; git commit -qm all
fresh() { # upstream's files only, checked out with the line endings of autocrlf $1
  local d
  for d in $core $core/libs/hbb_common $relay $relay/libs/hbb_common; do
    git -C $d config core.autocrlf "$1"
    (cd $d && find . -path ./.git -prune -o -path ./libs -prune -o -type f -print0 | xargs -0 rm -f)
    git -C $d reset -q --hard
  done
}
for eol in false true; do
  cr=0; [ $eol = false ] || cr=1
  fresh $eol; boot || fail "bootstrap.sh, autocrlf=$eol"
  [ "$(cat $core/src/new/mine.rs | tr -d '\r')" = mine ] && [ -f $relay/src/bin/tool.rs ] && [ -f $core/libs/hbb_common/src/shared.rs ] || fail "missing file not copied"
  # As Git writes the files next to it, so vendor/ is the same as when they were part of the patch.
  for f in $core/src/lib.rs $core/src/new/mine.rs; do
    [ "$(($(tr -dc '\r' <$f | wc -c) > 0))" = $cr ] || fail "line endings of $f, autocrlf=$eol"
  done
  boot || fail "bootstrap.sh again, files equal"
  ! grep -q added "$tmp/out" || fail "copied again"
done
fresh false; boot || fail "bootstrap.sh"
printf 'mine\r\n' >$core/src/new/mine.rs
boot || fail "equal but for the line endings"
[ "$(tr -dc '\r' <$core/src/new/mine.rs | wc -c)" -eq 1 ] || fail "file rewritten"

# Work in vendor/ is never overwritten.
echo edited >$core/src/new/mine.rs
! boot || fail "a different file was accepted"
grep -q "$core/src/new/mine.rs differs" "$tmp/out" || fail "the message does not name the file"
[ "$(cat $core/src/new/mine.rs)" = edited ] || fail "work in vendor/ overwritten"

# Nor an edit in patches/ which vendor/ lacks; but a second edit in vendor/ is taken, committed or not.
sleep 1; make || fail "edit in vendor/ not taken"
echo again >$core/src/new/mine.rs; make || fail "second edit in vendor/ not taken"
[ "$(cat patches/rustdesk/src/new/mine.rs)" = again ] || fail "patches/ is stale"
sleep 1; echo here >patches/rustdesk/src/new/mine.rs
! make || fail "an edit in patches/ was overwritten"
grep -q "patches/rustdesk/src/new/mine.rs has changes" "$tmp/out" && [ "$(cat patches/rustdesk/src/new/mine.rs)" = here ] || fail "edit in patches/ lost"
echo here >$core/src/new/mine.rs; make || fail "the same edit in both"

# Upstream has the path now: stop, whatever is in vendor/.
git -C $core add src/new/mine.rs; git -C $core commit -qm "upstream adds the file"
sed -i.bak -E "s/^(RUSTDESK_TAG=.* RUSTDESK_COMMIT=).*/\1$(pin $core)/" scripts/bootstrap.sh
! boot || fail "a file upstream has now was accepted"
grep -q "src/new/mine.rs is part of upstream now" "$tmp/out" || fail "wrong message"
echo "core files: all passed"
