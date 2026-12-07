#!/usr/bin/env python3
"""Write RELEASE_NOTES.md: short install section + GitHub auto-generated notes."""
import subprocess
import sys
from pathlib import Path


def main() -> int:
    if len(sys.argv) != 4:
        print("usage: write-release-notes.py <tag> <version> <owner/repo>", file=sys.stderr)
        return 2
    tag, version, repo = sys.argv[1], sys.argv[2], sys.argv[3]
    base = f"https://github.com/{repo}/releases/download/{tag}"
    header = f"""Rust port of the [Discourse MCP server](https://github.com/discourse/discourse-mcp) (`@discourse/mcp`): same tools, schemas, auth, transports and CLI flags, shipped as a single static binary.

## Install

Archives contain the `discourse-mcp` binary, `README.md` and `LICENSE`. Checksums are in `SHA256SUMS` and in each archive's `.sha256` sidecar.

**Linux (x86_64, static musl):**
```sh
curl -fsSL "{base}/discourse-mcp-{version}-x86_64-unknown-linux-musl.tar.gz" | tar -xz
sudo install -m 755 discourse-mcp-{version}-x86_64-unknown-linux-musl/discourse-mcp /usr/local/bin/
```

**macOS (universal):**
```sh
curl -fsSL "{base}/discourse-mcp-{version}-universal-apple-darwin.tar.gz" | tar -xz
sudo install -m 755 discourse-mcp-{version}-universal-apple-darwin/discourse-mcp /usr/local/bin/
```

**Windows:** download `discourse-mcp-{version}-x86_64-pc-windows-msvc.zip` (or the `aarch64` build) and put `discourse-mcp.exe` on your `PATH`.

Or: `curl -fsSL https://raw.githubusercontent.com/{repo}/{tag}/install.sh | sh`

Then: `discourse-mcp --site https://meta.discourse.org` (see the README for MCP client configuration).
"""
    notes = subprocess.check_output(
        ["gh", "api", f"repos/{repo}/releases/generate-notes", "-f", f"tag_name={tag}", "--jq", ".body"],
        text=True,
    )
    Path("RELEASE_NOTES.md").write_text(header + "\n" + notes)
    sys.stdout.write(header)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
