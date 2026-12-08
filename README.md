# discourse-mcp-rs

[![CI](https://github.com/galachad/discourse-mcp-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/galachad/discourse-mcp-rs/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/discourse-mcp-rs.svg)](https://crates.io/crates/discourse-mcp-rs)

A Rust port of the [Discourse MCP server](https://github.com/discourse/discourse-mcp)
(`@discourse/mcp`): it exposes a Discourse forum to AI agents as
[Model Context Protocol](https://modelcontextprotocol.io) tools, resources and prompts.

It is a drop-in replacement for the Node package: the binary is called `discourse-mcp`,
takes the same CLI flags and profile file, registers the same 143 tools with the same
names, descriptions and JSON input schemas, applies the same read-only/write gating and
auth rules, and speaks MCP over **stdio** or **loopback Streamable HTTP**. It ships as a
single static binary with no Node runtime.

> Original work © Discourse, MIT licensed. This port is an independent re-implementation
> and is not affiliated with or endorsed by Discourse. Parity is verified against
> `discourse/discourse-mcp` `main` at
> [`df2d0e8`](https://github.com/discourse/discourse-mcp/commit/df2d0e89c38dcc0fd27fabc3efa43f5e526b8c07)
> (package version 0.3.1).

## Install

**Prebuilt binary** (Linux static musl, macOS universal, Windows; checksum-verified):

```sh
curl -fsSL https://raw.githubusercontent.com/galachad/discourse-mcp-rs/main/install.sh | sh
# options: --version 0.1.2  --bin-dir /usr/local/bin  --from-source  --uninstall  --dry-run
```

Or download an archive from [Releases](https://github.com/galachad/discourse-mcp-rs/releases)
(`SHA256SUMS` plus a `.sha256` sidecar per archive). Targets:

| OS | Targets |
|---|---|
| Linux | `x86_64-unknown-linux-gnu`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-gnu`, `aarch64-unknown-linux-musl` |
| macOS | `aarch64-apple-darwin`, `x86_64-apple-darwin`, `universal-apple-darwin` |
| Windows | `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc` |

**From crates.io** (Rust 1.88+; installs the `discourse-mcp` binary):

```sh
cargo install discourse-mcp-rs --locked
```

Or from git: `cargo install --locked --git https://github.com/galachad/discourse-mcp-rs`

## Quick start

```sh
# read-only, pick the site at runtime with the discourse_select_site tool
discourse-mcp

# tethered to one site (discourse_select_site is hidden)
discourse-mcp --site https://meta.discourse.org

# enable writes with an admin API key
discourse-mcp --allow_writes \
  --auth_pairs '[{"site":"https://forum.example.com","api_key":"'$DISCOURSE_API_KEY'","api_username":"system"}]'

# only the Data Explorer tools
discourse-mcp --toolsets data_explorer --tools_mode discourse_api_only
```

MCP client configuration (e.g. Claude Desktop, Cursor):

```json
{
  "mcpServers": {
    "discourse": { "command": "discourse-mcp", "args": ["--site", "https://meta.discourse.org"] }
  }
}
```

## Configuration

Everything below matches the original; see its
[README](https://github.com/discourse/discourse-mcp#readme) for the long-form explanation.

| Flag | Default | Meaning |
|---|---|---|
| `--site <url>` | – | Tether to one site (validated via `/about.json`); hides `discourse_select_site` |
| `--auth_pairs <json>` | – | Per-site credentials (see below) |
| `--allow_writes` | `false` | Register mutation tools (writes are rate-limited to ~1 req/s). Bare flag or `--allow_writes true`; `--allow_writes false` disables |
| `--read_only <bool>` | – | Deprecated: `true` vetoes writes (conflicts with `--allow_writes`); `false` is ignored |
| `--toolsets <a,b,…\|all>` | default catalog | Built-in domains to expose (see below) |
| `--tools_mode <auto\|discourse_api_only\|tool_exec_api>` | `auto` | Also expose the site's remote tool-exec API tools |
| `--default-search <prefix>` | – | Prefix every search query, e.g. `tag:ai order:latest` |
| `--max-read-length <n>` | `50000` | Max characters of post content returned |
| `--allowed_upload_paths <csv\|json>` | – | Directories `discourse_upload_file` may read (no `~` expansion) |
| `--show_emails` | `false` | Include e-mail fields when authorized |
| `--timeout_ms <n>` / `--concurrency <n>` | `15000` / `4` | HTTP client settings |
| `--transport <stdio\|http>` / `--port <n>` | `stdio` / `3000` | Transport; HTTP is loopback-only, single session |
| `--log_level <silent\|error\|info\|debug>` | `info` | Logs go to stderr; secrets are never logged |
| `--profile <file.json>` | – | JSON profile with the same keys (`~` expands); flags override it. A missing or unreadable file logs a warning and the server continues without it; malformed JSON or an invalid profile schema is still fatal |
| `--cache_dir <path>` | – | Reserved (accepted, unused) |
| `--ca_cert <path>` | – | PEM bundle of extra trusted TLS root certificates (e.g. an internal corporate CA). Also accepted as profile key `ca_cert` or env `DISCOURSE_MCP_CA_CERT` (CLI > profile > env). `generate-user-api-key` accepts it too |
| `-h`/`--help`/`help`, `-v`/`--version`/`version` | | Print help or version and exit |

### TLS certificates (internal / corporate CAs)

Outbound HTTPS trusts, together:

* the bundled Mozilla (webpki) root list,
* the operating system trust store — Linux certificate files, the macOS keychain,
  the Windows certificate store — loaded with `rustls-native-certs`,
* `SSL_CERT_FILE` (a PEM bundle) and `SSL_CERT_DIR` (directories of PEM files), on
  every platform. As in OpenSSL, when either variable is set the OS store itself is
  not read, but the bundled Mozilla roots are still trusted,
* extra roots from `--ca_cert <pem>` (or profile `ca_cert`, or `DISCOURSE_MCP_CA_CERT`).

If the OS store cannot be read, a warning is logged and the bundled roots are kept.
An unreadable `--ca_cert` file, or one without PEM certificates, is a startup error.

```sh
discourse-mcp --site https://forum.internal.example --ca_cert /etc/ssl/corporate-ca.pem
SSL_CERT_FILE=/etc/ssl/corporate-ca.pem discourse-mcp --site https://forum.internal.example
```

**Auth** (`auth_pairs` entries are matched to the selected site):

* Admin API key: `{"site": "...", "api_key": "...", "api_username": "system"}`
* User API key: `{"site": "...", "user_api_key": "...", "user_api_client_id": "..."}` (wins over `api_key` for the same site)
* HTTP Basic in front of the forum: add `http_basic_user` / `http_basic_pass` to any entry.

**Generate a User API key** (device-authorization flow when the site supports it,
otherwise the legacy browser flow with a pasted payload):

```sh
discourse-mcp generate-user-api-key --site https://forum.example.com [--save-to profile.json]
#   --scopes read,write  --application-name "Discourse MCP"  --client-id discourse-mcp
#   --nonce <n>  --payload <encrypted payload>
```

**HTTP transport**: `discourse-mcp --transport http --port 3000` serves Streamable HTTP
(JSON responses) on `127.0.0.1` at `/mcp` (and `/`), validates `Host`/`Origin`, allows
exactly one MCP session per process (a second `initialize` is rejected; after `DELETE`
restart the process), caps bodies at 4 MiB, and exposes `GET /health`.

## Tools

`tools/list` output is byte-for-byte the original catalog (names, titles, descriptions,
input JSON schemas, annotations), embedded from the upstream build. Validation errors
reproduce zod's messages (`MCP error -32602: Input validation error: …`).

| Toolset | Tools (writes) | Default? | Notes |
|---|---|---|---|
| `site` | 1 | yes | `discourse_select_site` (hidden with `--site`) |
| `search` | 3 | yes | search, filter topics, post search |
| `topics` | 12 (5) | yes | read topic/post/selected posts, replies, latest; create/update post & topic, category |
| `users` | 5 (2) | yes | get/list users, user posts; create/update user |
| `chat` | 1 | yes | chat channel messages |
| `drafts` | 3 (2) | yes | get/save/delete drafts |
| `uploads` | 1 (1) | yes | upload by URL, base64 or allow-listed path |
| `data_explorer` | 5 (3) | yes | get/run/create/update/delete queries |
| `private_messages` | 5 (3) | yes | list/read/create/reply/invite |
| `activity` | 6 | opt-in | replies, latest posts, view stats, summaries, directory, user actions |
| `administration` | 3 (1) | opt-in | categories, user activation |
| `site_settings` | 2 (1) | opt-in | list/update non-secret settings |
| `webhooks` | 8 (5) | opt-in | CRUD, events, ping, redeliver (secrets redacted) |
| `themes` | 11 (9) | opt-in | list/get/create/install/update/fields/settings/translations/sync/assets/delete |
| `groups` | 25 (20) | opt-in | groups, members/owners by username/id/email, requests, invites |
| `tag_groups` | 6 (3) | opt-in | search/list/get/create/update/delete with conflict detection |
| `moderation` | 7 (1) | opt-in | review queue, reviewables, revisions, user summary, perform action |
| `workflows` | 18 (8) | opt-in | Discourse Workflows: CRUD, operations, runs, executions, versions |
| `ai_agents` | 8 (5) | opt-in | Discourse AI agents incl. import/export |
| `ai_custom_tools` | 9 (5) | opt-in | scripted tools + authoring guide |
| `ai_features` | 4 (1) | opt-in | feature modules and their settings |
| `analytics` | 3 | opt-in | report catalog, reports, Solved dashboard |
| `ai_insights` | 3 | opt-in | topic summaries, semantic search, sentiment |

Counts: 16 tools by default (read-only), 32 with `--allow_writes`, 68 with
`--toolsets all`, 143 with both (one fewer each when tethered with `--site`).
Resources (site, categories, tags, groups, drafts, Data Explorer, AI custom-tool guide),
resource templates and prompts are ported as well.

## Verification

* **Differential parity harness** ([`tools/differential`](tools/differential)): runs the
  original TypeScript server and this port against the same mocked Discourse API and
  compares every MCP response *and* every upstream HTTP request (method, path, query,
  body, auth headers). ~200 scenario cases plus ~1600 generated invalid-input calls across
  all 143 tools; all identical. Runs in CI on every push.
* **Rust tests**: unit tests plus integration tests that drive the compiled binary over
  stdio and HTTP against a `wiremock` Discourse, and the key-generator device flow with
  real RSA-OAEP encryption.

## Known differences

* The server identifies itself as `discourse-mcp-rs` (with this crate's version) in
  `initialize`; the original says `@discourse/mcp`.
* `tools/list` omits the MCP `execution` (task-support) field, which the Rust SDK
  (`rmcp`) does not model.
* Unknown CLI flags are rejected with an error; the original silently ignores them.
* String truncation counts Unicode scalar values in a few places where JavaScript counts
  UTF-16 code units, so cuts through astral-plane characters (emoji) can differ by one.
* Tag-group sorting approximates JavaScript `localeCompare`.
* Messages for malformed *upstream* payloads (zod errors on server responses) are
  approximated; input validation messages are exact.
* `discourse_ai_get_feature_config` reads its two upstream endpoints sequentially rather
  than concurrently.
* TLS: the original uses Node's TLS stack, which honours `NODE_EXTRA_CA_CERTS`. This port
  uses rustls and trusts the OS store plus the bundled Mozilla roots; use `--ca_cert`,
  `DISCOURSE_MCP_CA_CERT`, `SSL_CERT_FILE` or `SSL_CERT_DIR` for extra roots.
* A missing or unreadable `--profile` file logs `Warning: cannot read profile …` (at
  INFO) and the server continues without a profile. The original exits with
  `Failed to load profile`. A profile that is readable but malformed is fatal in both.
* The expected `404` for `GET /ai/tools` on sites without the Discourse AI plugin is
  logged at DEBUG (the original logs it at ERROR).
* Boolean flags (`--allow_writes`, `--read_only`, `--show_emails`) accept a bare flag
  (= `true`) and `--flag true|false`, as the original does. A value other than
  `true`/`false` (e.g. `--allow_writes yes`) is rejected with an error; the original
  keeps it as a string.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
sh scripts/test-install.sh
```

Release: push a `v*` tag; `.github/workflows/release.yml` builds the 9 targets, packages
them with `scripts/package-release.sh`, and publishes archives, `.sha256` sidecars and a
combined `SHA256SUMS`.

## License

MIT — see [LICENSE](LICENSE). Copyright © 2025 Discourse (original `@discourse/mcp`) and
© 2026 galachad (Rust port).
