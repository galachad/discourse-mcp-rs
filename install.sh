#!/bin/sh
# Install the discourse-mcp binary (Rust port of @discourse/mcp).
#
#   curl -fsSL https://raw.githubusercontent.com/galachad/discourse-mcp-rs/main/install.sh | sh
#   curl -fsSL .../install.sh | sh -s -- --version 0.1.0 --bin-dir /usr/local/bin
#
# Prefers a prebuilt GitHub Release asset for this OS/arch (Linux: static musl,
# macOS: universal, Windows via Git Bash/MSYS: MSVC zip), verifies its SHA-256,
# and falls back to `cargo install --git`. POSIX sh. See --help.

set -eu

REPO_URL="https://github.com/galachad/discourse-mcp-rs"
BIN_NAME="discourse-mcp"

usage() {
  cat <<'USAGE'
Install the discourse-mcp binary (Rust port of the Discourse MCP server).

Usage: install.sh [options]

  --bin-dir DIR    Install directory (default: $DISCOURSE_MCP_BIN_DIR or ~/.local/bin).
  --version VER    Release to install, e.g. 0.1.0 or v0.1.0
                   (default: $DISCOURSE_MCP_VERSION or the latest release).
  --target TRIPLE  Override the detected release target.
  --from-source    Skip prebuilt assets and run `cargo install --git`.
  --force          Reinstall even if discourse-mcp is already in the bin dir.
  --uninstall      Remove a binary previously installed into the bin dir.
  --dry-run        Print actions without changing anything.
  -h, --help       Show this help.

After installing, point your MCP client at the binary, e.g.:
  discourse-mcp --site https://meta.discourse.org
USAGE
}

opt_dir="${DISCOURSE_MCP_BIN_DIR:-$HOME/.local/bin}"
opt_version="${DISCOURSE_MCP_VERSION:-}"
opt_target=""
opt_source=0
opt_force=0
opt_uninstall=0
opt_dry=0

need_arg() { [ "$2" -ge 2 ] || { printf 'error: %s requires an argument\n' "$1" >&2; exit 2; }; }

while [ $# -gt 0 ]; do
  case "$1" in
    --bin-dir) need_arg "$1" $#; opt_dir=$2; shift 2 ;;
    --bin-dir=*) opt_dir=${1#--bin-dir=}; shift ;;
    --version) need_arg "$1" $#; opt_version=$2; shift 2 ;;
    --version=*) opt_version=${1#--version=}; shift ;;
    --target) need_arg "$1" $#; opt_target=$2; shift 2 ;;
    --target=*) opt_target=${1#--target=}; shift ;;
    --from-source) opt_source=1; shift ;;
    --force) opt_force=1; shift ;;
    --uninstall) opt_uninstall=1; shift ;;
    --dry-run) opt_dry=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'error: unknown argument %s (try --help)\n' "$1" >&2; exit 2 ;;
  esac
done

log() { printf '%s\n' "$*"; }
err() { printf 'error: %s\n' "$*" >&2; }
have_cmd() { command -v "$1" >/dev/null 2>&1; }
run() {
  if [ "$opt_dry" -eq 1 ]; then
    printf 'dry-run: %s\n' "$*"
    return 0
  fi
  "$@"
}

TMP_DIR=""
cleanup() { [ -n "$TMP_DIR" ] && [ -d "$TMP_DIR" ] && rm -rf "$TMP_DIR"; return 0; }
trap cleanup EXIT

release_target() {
  if [ -n "$opt_target" ]; then
    printf '%s\n' "$opt_target"
    return 0
  fi
  _os=$(uname -s)
  _arch=$(uname -m)
  case "$_arch" in
    x86_64|amd64) _arch=x86_64 ;;
    aarch64|arm64) _arch=aarch64 ;;
    *) return 1 ;;
  esac
  case "$_os" in
    Linux) printf '%s\n' "${_arch}-unknown-linux-musl" ;;
    Darwin) printf '%s\n' "universal-apple-darwin" ;;
    MINGW*|MSYS*|CYGWIN*) printf '%s\n' "${_arch}-pc-windows-msvc" ;;
    *) return 1 ;;
  esac
}

release_tag() {
  if [ -n "$opt_version" ]; then
    case "$opt_version" in
      v*) printf '%s\n' "$opt_version" ;;
      *) printf 'v%s\n' "$opt_version" ;;
    esac
    return 0
  fi
  have_cmd curl || return 1
  _url=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$REPO_URL/releases/latest") || return 1
  _tag=${_url##*/}
  case "$_tag" in
    v*) printf '%s\n' "$_tag" ;;
    *) return 1 ;;
  esac
}

verify_sha256() {
  _dir=$(dirname -- "$1")
  _base=$(basename -- "$1")
  if have_cmd sha256sum; then
    (cd "$_dir" && sha256sum -c "${_base}.sha256" >/dev/null)
  elif have_cmd shasum; then
    (cd "$_dir" && shasum -a 256 -c "${_base}.sha256" >/dev/null)
  else
    log "warning: no sha256sum/shasum; skipping checksum verification of $_base"
  fi
}

install_prebuilt() {
  _target=$1
  have_cmd curl || return 1
  _tag=$(release_tag) || return 1
  _ver=${_tag#v}
  case "$_target" in
    *windows*) _asset="${BIN_NAME}-${_ver}-${_target}.zip"; _exe="${BIN_NAME}.exe" ;;
    *) _asset="${BIN_NAME}-${_ver}-${_target}.tar.gz"; _exe="${BIN_NAME}" ;;
  esac
  _base="$REPO_URL/releases/download/${_tag}"
  if [ "$opt_dry" -eq 1 ]; then
    log "dry-run: would download $_base/$_asset, verify $_asset.sha256 and install $opt_dir/$_exe"
    return 0
  fi
  TMP_DIR=$(mktemp -d 2>/dev/null || { d="${TMPDIR:-/tmp}/discourse-mcp.$$"; mkdir -p "$d"; printf '%s\n' "$d"; })
  log "Downloading $_asset ($_tag) ..."
  curl -fsSL -o "$TMP_DIR/$_asset" "$_base/$_asset" || return 1
  curl -fsSL -o "$TMP_DIR/$_asset.sha256" "$_base/$_asset.sha256" || { err "missing checksum for $_asset"; return 1; }
  verify_sha256 "$TMP_DIR/$_asset" || { err "checksum mismatch for $_asset"; exit 1; }
  case "$_asset" in
    *.zip)
      if have_cmd unzip; then
        unzip -q "$TMP_DIR/$_asset" -d "$TMP_DIR"
      else
        PY=python3; have_cmd python3 || PY=python
        "$PY" -c 'import sys, zipfile; zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])' "$TMP_DIR/$_asset" "$TMP_DIR"
      fi
      ;;
    *) tar -xzf "$TMP_DIR/$_asset" -C "$TMP_DIR" ;;
  esac
  _bin="$TMP_DIR/${BIN_NAME}-${_ver}-${_target}/$_exe"
  [ -f "$_bin" ] || { err "archive $_asset did not contain $_exe"; return 1; }
  mkdir -p "$opt_dir"
  cp "$_bin" "$opt_dir/$_exe"
  chmod +x "$opt_dir/$_exe" 2>/dev/null || true
  log "installed $opt_dir/$_exe ($("$opt_dir/$_exe" --version 2>/dev/null || printf '%s' "$_tag"), $_target)"
  case ":$PATH:" in
    *":$opt_dir:"*) ;;
    *) log "Tip: add $opt_dir to PATH, e.g. export PATH=\"$opt_dir:\$PATH\"" ;;
  esac
}

install_source() {
  have_cmd cargo || { err "cargo is not on PATH; install Rust from https://rustup.rs or download a release from $REPO_URL/releases"; exit 1; }
  if [ -n "$opt_version" ]; then
    _tag=$(release_tag)
    run cargo install --locked --git "$REPO_URL" --tag "$_tag" --root "$(dirname -- "$opt_dir")"
  else
    run cargo install --locked --git "$REPO_URL" --root "$(dirname -- "$opt_dir")"
  fi
}

if [ "$opt_uninstall" -eq 1 ]; then
  _removed=0
  for _f in "$opt_dir/$BIN_NAME" "$opt_dir/$BIN_NAME.exe"; do
    if [ -f "$_f" ]; then
      run rm -f "$_f"
      log "removed $_f"
      _removed=1
    fi
  done
  [ "$_removed" -eq 1 ] || log "nothing to remove in $opt_dir"
  exit 0
fi

if [ "$opt_force" -eq 0 ] && { [ -x "$opt_dir/$BIN_NAME" ] || [ -x "$opt_dir/$BIN_NAME.exe" ]; }; then
  log "$BIN_NAME is already installed in $opt_dir (use --force to reinstall)"
  exit 0
fi

if [ "$opt_source" -eq 0 ] && _target=$(release_target); then
  if install_prebuilt "$_target"; then
    exit 0
  fi
  log "No matching prebuilt asset; falling back to cargo install"
fi
install_source
