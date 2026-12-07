# Differential parity harness

Runs the original TypeScript server and this Rust port side by side against the
same mocked Discourse API (`mock.py`) and compares every MCP response **and**
every upstream HTTP request (method, path, query, body, auth headers).

```sh
# build the reference (discourse/discourse-mcp at the pinned commit)
git clone https://github.com/discourse/discourse-mcp /tmp/discourse-mcp
git -C /tmp/discourse-mcp checkout df2d0e89c38dcc0fd27fabc3efa43f5e526b8c07
(cd /tmp/discourse-mcp && npm ci && npm run build)

cargo build
TS_ENTRY=/tmp/discourse-mcp/dist/index.js python3 run.py cases_*.json
```

* `cases_*.json` — one list of cases per domain; a case is
  `{name, rules, calls, auth?, args?, unordered_log?}`. `rules` are regex routes
  answered by the mock (anything unmatched gets `sink.json`).
* `gen_*.py` regenerate the case files.
* Env: `TS_ENTRY`, `RS_BIN` (default `../../target/debug/discourse-mcp`),
  `ONLY=<substring>`, `V=1` (print passing outputs), `J=<threads>`.
* Exit status is non-zero when any case differs. The only normalisation is
  dropping `tools[].execution` from `tools/list` (rmcp has no such field).
