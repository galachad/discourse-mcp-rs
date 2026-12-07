#!/bin/sh
# Exercise install.sh without network access: help, argument errors, dry runs,
# and the keep/uninstall paths for an existing binary.
set -eu

ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
INSTALL="$ROOT/install.sh"
fail=0
pass=0
check() {
  _msg=$1
  shift
  if "$@"; then pass=$((pass + 1)); else printf 'FAIL: %s\n' "$_msg" >&2; fail=$((fail + 1)); fi
}

check "--help exits 0" sh -c 'sh "$1" --help >/dev/null' _ "$INSTALL"
out=$(sh "$INSTALL" --bogus 2>&1 || true)
check "unknown flag is rejected" sh -c 'printf "%s" "$1" | grep -q "unknown argument"' _ "$out"

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

out=$(HOME="$TMP" sh "$INSTALL" --dry-run --version 0.1.0 --target x86_64-unknown-linux-musl --bin-dir "$TMP/bin")
check "dry run names the musl asset" sh -c 'printf "%s" "$1" | grep -q "discourse-mcp-0.1.0-x86_64-unknown-linux-musl.tar.gz"' _ "$out"
check "dry run installs nothing" test ! -e "$TMP/bin/discourse-mcp"

out=$(HOME="$TMP" sh "$INSTALL" --dry-run --version v0.1.0 --target x86_64-pc-windows-msvc --bin-dir "$TMP/bin")
check "dry run names the windows zip" sh -c 'printf "%s" "$1" | grep -q "discourse-mcp-0.1.0-x86_64-pc-windows-msvc.zip"' _ "$out"

mkdir -p "$TMP/bin"
: > "$TMP/bin/discourse-mcp"
chmod +x "$TMP/bin/discourse-mcp"
out=$(sh "$INSTALL" --bin-dir "$TMP/bin" --version 0.1.0)
check "existing install is kept without --force" sh -c 'printf "%s" "$1" | grep -q "already installed"' _ "$out"
sh "$INSTALL" --uninstall --bin-dir "$TMP/bin" >/dev/null
check "uninstall removes the binary" test ! -e "$TMP/bin/discourse-mcp"

printf '%s passed, %s failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
