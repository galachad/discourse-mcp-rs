//! Command-line flags, JSON profile loading and merge (index.ts, util/cli.ts).

use std::path::PathBuf;

use anyhow::bail;
use clap::Parser;
use serde::Deserialize;
use serde_json::Value;

use crate::ctx::ToolsMode;
use crate::logger::LogLevel;
use crate::site::AuthOverride;

pub const DEFAULT_TIMEOUT_MS: u64 = 15_000;

pub fn help_text() -> String {
    format!(
        "Discourse MCP server (Rust port of discourse/discourse-mcp) v{}

Usage:
  discourse-mcp [options]
  discourse-mcp generate-user-api-key [options]

Information:
  -h, --help, help                 Show this help and exit
  -v, --version, version           Show the package version and exit

Configuration:
  --profile <path>                 JSON profile (~, ~/ and ~\\ expand for the current user)
  --site <url>                     Tether and preselect one Discourse site
  --auth_pairs <json>              Site-specific API/User API credentials
  --allow_writes [boolean]         Enable mutation tools (default: false); bare flag = true
  --read_only [boolean]            Deprecated: true vetoes writes; false has no effect
  --tools_mode <mode>              auto, discourse_api_only, or tool_exec_api
  --toolsets <domains>             Comma-separated built-in domains or all
                                   Includes opt-in administration, groups, tag_groups,
                                   moderation, workflows, and AI administration domains
  --default-search <prefix>        Prefix applied to every search query
  --max-read-length <number>       Maximum returned post-content characters
  --allowed_upload_paths <paths>   Comma-separated/JSON upload allowlist (no ~ expansion)
  --show_emails [boolean]          Include email fields when authorized; bare flag = true
  --transport <stdio|http>         MCP transport (default: stdio)
  --port <number>                  Loopback HTTP port (default: 3000)
  --timeout_ms <number>            Upstream request timeout (default: 15000)
  --concurrency <number>           Reserved compatibility option (default: 4)
  --log_level <level>              silent, error, info, or debug
  --cache_dir <path>               Reserved compatibility option
  --ca_cert <path>                 PEM bundle of extra trusted root certificates (e.g. an
                                   internal corporate CA); also read from profile ca_cert
                                   or the DISCOURSE_MCP_CA_CERT environment variable

Every flag also accepts the dashed spelling (e.g. --allow-writes, --log-level).
See README.md for profile, authentication, toolset, and HTTP-session examples.
",
        env!("CARGO_PKG_VERSION")
    )
}

/// Which metadata request (if any) appears before `--`.
pub fn top_level_metadata(args: &[String]) -> Option<&'static str> {
    for a in args {
        match a.as_str() {
            "--" => break,
            "--help" | "-h" | "help" => return Some("help"),
            "--version" | "-v" | "version" => return Some("version"),
            _ => {}
        }
    }
    None
}

#[derive(Parser, Debug, Default)]
#[command(
    name = "discourse-mcp",
    disable_help_flag = true,
    disable_version_flag = true
)]
pub struct Flags {
    #[arg(long)]
    pub profile: Option<String>,
    #[arg(long)]
    pub site: Option<String>,
    #[arg(long = "auth_pairs", alias = "auth-pairs")]
    pub auth_pairs: Option<String>,
    #[arg(long = "allow_writes", alias = "allow-writes", num_args = 0..=1, default_missing_value = "true")]
    pub allow_writes: Option<bool>,
    #[arg(long = "read_only", alias = "read-only", num_args = 0..=1, default_missing_value = "true")]
    pub read_only: Option<bool>,
    #[arg(long = "timeout_ms", alias = "timeout-ms")]
    pub timeout_ms: Option<u64>,
    #[arg(long)]
    pub concurrency: Option<u64>,
    #[arg(long = "cache_dir", alias = "cache-dir")]
    pub cache_dir: Option<String>,
    #[arg(long = "log_level", alias = "log-level")]
    pub log_level: Option<String>,
    #[arg(long = "show_emails", alias = "show-emails", num_args = 0..=1, default_missing_value = "true")]
    pub show_emails: Option<bool>,
    #[arg(long = "tools_mode", alias = "tools-mode")]
    pub tools_mode: Option<String>,
    #[arg(long)]
    pub toolsets: Option<String>,
    #[arg(
        long = "default-search",
        alias = "default_search",
        allow_hyphen_values = true
    )]
    pub default_search: Option<String>,
    #[arg(long = "max-read-length", alias = "max_read_length")]
    pub max_read_length: Option<u64>,
    #[arg(long = "allowed_upload_paths", alias = "allowed-upload-paths")]
    pub allowed_upload_paths: Option<String>,
    #[arg(long)]
    pub transport: Option<String>,
    #[arg(long)]
    pub port: Option<u16>,
    #[arg(long = "ca_cert", alias = "ca-cert")]
    pub ca_cert: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum StrOrList {
    Str(String),
    List(Vec<String>),
}

impl StrOrList {
    fn into_vec(self) -> Vec<String> {
        match self {
            StrOrList::Str(s) => vec![s],
            StrOrList::List(l) => l,
        }
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub auth_pairs: Option<Vec<AuthOverride>>,
    pub read_only: Option<bool>,
    pub allow_writes: Option<bool>,
    pub timeout_ms: Option<u64>,
    pub concurrency: Option<u64>,
    /// Reserved compatibility option (accepted, unused), as in the original.
    #[allow(dead_code)]
    pub cache_dir: Option<String>,
    pub log_level: Option<String>,
    pub show_emails: Option<bool>,
    pub tools_mode: Option<String>,
    pub toolsets: Option<StrOrList>,
    pub site: Option<String>,
    pub default_search: Option<String>,
    pub max_read_length: Option<u64>,
    pub transport: Option<String>,
    pub port: Option<u16>,
    pub allowed_upload_paths: Option<StrOrList>,
    pub ca_cert: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transport {
    Stdio,
    Http,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub auth_pairs: Vec<AuthOverride>,
    pub read_only: Option<bool>,
    pub allow_writes: bool,
    pub timeout_ms: u64,
    pub concurrency: u64,
    /// Reserved compatibility option (accepted, unused), as in the original.
    #[allow(dead_code)]
    pub cache_dir: Option<String>,
    pub log_level: LogLevel,
    pub show_emails: bool,
    pub tools_mode: ToolsMode,
    pub toolsets: Option<Vec<String>>,
    pub site: Option<String>,
    pub default_search: Option<String>,
    pub max_read_length: usize,
    pub transport: Transport,
    pub port: u16,
    pub allowed_upload_paths: Option<Vec<String>>,
    /// Extra PEM root certificates (`--ca_cert`, profile `ca_cert`, or
    /// `DISCOURSE_MCP_CA_CERT`).
    pub ca_cert: Option<String>,
}

/// Expand only a leading current-user `~` segment.
pub fn expand_home(path: &str) -> PathBuf {
    let re = regex::Regex::new(r"^~($|[\\/])").unwrap();
    if re.is_match(path) {
        if let Some(home) = dirs::home_dir() {
            return PathBuf::from(format!("{}{}", home.display(), &path[1..]));
        }
    }
    PathBuf::from(path)
}

/// Load the JSON profile.
///
/// A missing or unreadable profile file yields an empty profile plus a warning
/// (the server continues anonymously, unless flags or auth pairs supply
/// credentials). A readable file with malformed JSON or an invalid profile
/// schema stays fatal, as in the original.
pub fn load_profile(path: Option<&str>) -> anyhow::Result<(Profile, Option<String>)> {
    let Some(p) = path else {
        return Ok((Profile::default(), None));
    };
    let txt = match std::fs::read_to_string(expand_home(p)) {
        Ok(t) => t,
        Err(e) => {
            return Ok((
                Profile::default(),
                Some(format!(
                    "Warning: cannot read profile {p} ({e}); continuing without a profile"
                )),
            ));
        }
    };
    let parsed: anyhow::Result<Profile> = (|| {
        let raw: Value = serde_json::from_str(&txt)?;
        serde_json::from_value(raw).map_err(|e| anyhow::anyhow!("Invalid profile JSON: {e}"))
    })();
    parsed
        .map(|p| (p, None))
        .map_err(|e| anyhow::anyhow!("Failed to load profile: {e}"))
}

fn parse_auth_pairs(v: &str, source: &str) -> anyhow::Result<Option<Vec<AuthOverride>>> {
    let t = v.trim();
    if t.is_empty() {
        return Ok(None);
    }
    let parsed: Value = serde_json::from_str(t)
        .map_err(|e| anyhow::anyhow!("Failed to parse auth_pairs {source} as JSON: {e}"))?;
    if !parsed.is_array() {
        bail!("auth_pairs {source} must be a JSON array");
    }
    let list: Vec<AuthOverride> = serde_json::from_value(parsed)
        .map_err(|e| anyhow::anyhow!("Invalid configuration: auth_pairs {source}: {e}"))?;
    Ok(Some(list))
}

fn parse_upload_paths(v: &str, source: &str) -> anyhow::Result<Vec<String>> {
    let t = v.trim();
    if t.starts_with('[') {
        let parsed: Value = serde_json::from_str(t).map_err(|e| {
            anyhow::anyhow!("Failed to parse allowed_upload_paths {source} as JSON: {e}")
        })?;
        let Value::Array(items) = parsed else {
            bail!("allowed_upload_paths {source} must be an array");
        };
        return Ok(items.iter().map(crate::js::js_string).collect());
    }
    Ok(v.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect())
}

pub fn merge(profile: Profile, flags: Flags) -> anyhow::Result<Config> {
    let auth_pairs = match flags.auth_pairs.as_deref() {
        Some(v) => parse_auth_pairs(v, "from CLI")?,
        None => None,
    }
    .or(profile.auth_pairs)
    .unwrap_or_default();
    for p in &auth_pairs {
        if url::Url::parse(&p.site).is_err() {
            bail!(
                "Invalid configuration: auth_pairs site must be a URL: {}",
                p.site
            );
        }
    }
    let log_level_s = flags
        .log_level
        .or(profile.log_level)
        .unwrap_or_else(|| "info".into());
    let log_level = LogLevel::parse(&log_level_s).ok_or_else(|| {
        anyhow::anyhow!("Invalid configuration: log_level must be silent, error, info, or debug")
    })?;
    let tools_mode_s = flags
        .tools_mode
        .or(profile.tools_mode)
        .unwrap_or_else(|| "auto".into());
    let tools_mode = ToolsMode::parse(&tools_mode_s).ok_or_else(|| {
        anyhow::anyhow!(
            "Invalid configuration: tools_mode must be auto, discourse_api_only, or tool_exec_api"
        )
    })?;
    let toolsets = match flags.toolsets {
        Some(t) => Some(crate::catalog::parse_toolsets(&[t], "from CLI")?),
        None => match profile.toolsets {
            Some(t) => Some(crate::catalog::parse_toolsets(
                &t.into_vec(),
                "from profile",
            )?),
            None => None,
        },
    };
    let allowed_upload_paths = match flags.allowed_upload_paths.as_deref() {
        Some(v) => Some(parse_upload_paths(v, "from CLI")?),
        None => match profile.allowed_upload_paths {
            Some(StrOrList::List(l)) => Some(l),
            Some(StrOrList::Str(s)) => Some(parse_upload_paths(&s, "from profile")?),
            None => None,
        },
    };
    let transport = match flags
        .transport
        .or(profile.transport)
        .as_deref()
        .unwrap_or("stdio")
    {
        "stdio" => Transport::Stdio,
        "http" => Transport::Http,
        other => bail!("Invalid configuration: transport must be stdio or http, got {other}"),
    };
    let site = flags.site.or(profile.site);
    if let Some(s) = &site {
        if url::Url::parse(s).is_err() {
            bail!("Invalid configuration: site must be a URL: {s}");
        }
    }
    let positive = |v: Option<u64>, name: &str, d: u64| -> anyhow::Result<u64> {
        match v {
            Some(0) => bail!("Invalid configuration: {name} must be a positive integer"),
            Some(n) => Ok(n),
            None => Ok(d),
        }
    };
    let cfg = Config {
        auth_pairs,
        read_only: flags.read_only.or(profile.read_only),
        allow_writes: flags.allow_writes.or(profile.allow_writes).unwrap_or(false),
        timeout_ms: positive(
            flags.timeout_ms.or(profile.timeout_ms),
            "timeout_ms",
            DEFAULT_TIMEOUT_MS,
        )?,
        concurrency: positive(flags.concurrency.or(profile.concurrency), "concurrency", 4)?,
        cache_dir: flags.cache_dir.or(profile.cache_dir),
        log_level,
        show_emails: flags.show_emails.or(profile.show_emails).unwrap_or(false),
        tools_mode,
        toolsets,
        site,
        default_search: flags.default_search.or(profile.default_search),
        max_read_length: positive(
            flags.max_read_length.or(profile.max_read_length),
            "max_read_length",
            50_000,
        )? as usize,
        transport,
        port: match flags.port.or(profile.port) {
            Some(0) => bail!("Invalid configuration: port must be a positive integer"),
            Some(p) => p,
            None => 3000,
        },
        allowed_upload_paths,
        ca_cert: flags
            .ca_cert
            .or(profile.ca_cert)
            .or_else(|| std::env::var(crate::tls::CA_CERT_ENV).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
    };
    if cfg.allow_writes && cfg.read_only == Some(true) {
        bail!(
            "Invalid configuration: allow_writes=true conflicts with read_only=true (from CLI or profile); remove read_only=true to enable writes, or remove allow_writes=true to remain read-only"
        );
    }
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(args: &[&str]) -> Flags {
        let mut v = vec!["discourse-mcp"];
        v.extend_from_slice(args);
        Flags::try_parse_from(v).unwrap()
    }

    #[test]
    fn flag_spellings_and_bool_forms() {
        let f = flags(&[
            "--allow_writes",
            "--log-level",
            "debug",
            "--default-search",
            "-tag:x",
            "--show_emails=false",
        ]);
        assert_eq!(f.allow_writes, Some(true));
        assert_eq!(f.show_emails, Some(false));
        assert_eq!(f.default_search.as_deref(), Some("-tag:x"));
        let f = flags(&["--allow-writes", "false"]);
        assert_eq!(f.allow_writes, Some(false));
    }

    #[test]
    fn flags_override_profile() {
        let profile: Profile = serde_json::from_value(serde_json::json!({
            "site": "https://a.example", "allow_writes": true, "toolsets": ["users", "uploads"],
            "allowed_upload_paths": "/a, /b", "auth_pairs": [{"site": "https://a.example", "api_key": "k", "api_username": "system"}]
        }))
        .unwrap();
        let cfg = merge(profile, flags(&["--site", "https://b.example"])).unwrap();
        assert_eq!(cfg.site.as_deref(), Some("https://b.example"));
        assert!(cfg.allow_writes);
        assert_eq!(cfg.toolsets.unwrap(), vec!["users", "uploads"]);
        assert_eq!(cfg.allowed_upload_paths.unwrap(), vec!["/a", "/b"]);
        assert_eq!(cfg.auth_pairs.len(), 1);
    }

    #[test]
    fn read_only_conflicts_with_writes() {
        assert!(
            merge(
                Profile::default(),
                flags(&["--allow_writes", "--read_only", "true"])
            )
            .is_err()
        );
        assert!(merge(Profile::default(), flags(&["--read_only", "false"])).is_ok());
    }

    #[test]
    fn strict_profile_and_auth_pairs() {
        assert!(serde_json::from_value::<Profile>(serde_json::json!({"bogus": 1})).is_err());
        assert!(
            merge(
                Profile::default(),
                flags(&["--auth_pairs", r#"[{"site":"https://x","nope":1}]"#])
            )
            .is_err()
        );
        assert!(
            merge(
                Profile::default(),
                flags(&["--auth_pairs", r#"{"site":"https://x"}"#])
            )
            .is_err()
        );
        assert!(merge(Profile::default(), flags(&["--toolsets", "bogus"])).is_err());
    }

    #[test]
    fn upload_paths_json_or_csv() {
        let c = merge(
            Profile::default(),
            flags(&["--allowed_upload_paths", r#"["/x","/y"]"#]),
        )
        .unwrap();
        assert_eq!(c.allowed_upload_paths.unwrap(), vec!["/x", "/y"]);
    }

    #[test]
    fn metadata_detection() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            top_level_metadata(&s(&["--site", "x", "help"])),
            Some("help")
        );
        assert_eq!(top_level_metadata(&s(&["-v"])), Some("version"));
        assert_eq!(top_level_metadata(&s(&["--", "help"])), None);
    }

    #[test]
    fn missing_profile_warns_and_continues_but_malformed_is_fatal() {
        let (p, w) = load_profile(Some("/definitely/missing/profile.json")).unwrap();
        assert!(p.site.is_none());
        assert!(w.unwrap().contains("cannot read profile"));
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("bad.json");
        std::fs::write(&bad, "{not json").unwrap();
        let err = load_profile(Some(bad.to_str().unwrap()))
            .unwrap_err()
            .to_string();
        assert!(err.contains("Failed to load profile"), "{err}");
        let unknown = dir.path().join("unknown.json");
        std::fs::write(&unknown, r#"{"bogus": 1}"#).unwrap();
        assert!(load_profile(Some(unknown.to_str().unwrap())).is_err());
        let ok = dir.path().join("ok.json");
        std::fs::write(&ok, r#"{"ca_cert": "/ca.pem"}"#).unwrap();
        let (p, w) = load_profile(Some(ok.to_str().unwrap())).unwrap();
        assert!(w.is_none());
        assert_eq!(p.ca_cert.as_deref(), Some("/ca.pem"));
    }

    #[test]
    fn ca_cert_flag_spellings() {
        assert_eq!(
            flags(&["--ca_cert", "/a.pem"]).ca_cert.as_deref(),
            Some("/a.pem")
        );
        assert_eq!(
            flags(&["--ca-cert=/b.pem"]).ca_cert.as_deref(),
            Some("/b.pem")
        );
    }

    #[test]
    fn home_expansion() {
        let h = dirs::home_dir().unwrap();
        assert_eq!(expand_home("~/p.json"), h.join("p.json"));
        assert_eq!(expand_home("~other/p.json"), PathBuf::from("~other/p.json"));
    }
}
