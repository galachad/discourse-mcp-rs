//! discourse-mcp: a Rust port of the Discourse MCP server.

mod catalog;
mod config;
mod ctx;
mod directories;
mod http;
mod http_transport;
mod js;
mod keygen;
mod logger;
mod remote;
mod resources;
mod resp;
mod safe_file;
mod server;
mod site;
mod tls;
mod tools;

use std::sync::Arc;

use clap::Parser;
use rmcp::ServiceExt;

use crate::config::{Config, Flags, Transport};
use crate::ctx::{Ctx, Options, ToolsMode};
use crate::logger::Logger;
use crate::site::SiteState;

pub async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
}

fn redacted_config(cfg: &Config) -> String {
    let pairs: Vec<serde_json::Value> = cfg
        .auth_pairs
        .iter()
        .map(|p| {
            let mut v = serde_json::to_value(p).unwrap_or_default();
            if let Some(m) = v.as_object_mut() {
                for k in ["api_key", "user_api_key", "http_basic_pass"] {
                    if m.get(k).is_some_and(|x| !x.is_null()) {
                        m.insert(k.into(), "***".into());
                    }
                }
            }
            v
        })
        .collect();
    serde_json::json!({
        "auth_pairs": pairs,
        "allow_writes": cfg.allow_writes,
        "read_only": cfg.read_only,
        "timeout_ms": cfg.timeout_ms,
        "concurrency": cfg.concurrency,
        "log_level": cfg.log_level.as_str(),
        "show_emails": cfg.show_emails,
        "tools_mode": cfg.tools_mode.as_str(),
        "toolsets": cfg.toolsets,
        "site": cfg.site,
        "default_search": cfg.default_search,
        "max_read_length": cfg.max_read_length,
        "transport": if cfg.transport == Transport::Http { "http" } else { "stdio" },
        "port": cfg.port,
        "allowed_upload_paths": cfg.allowed_upload_paths,
    })
    .to_string()
}

async fn run() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("generate-user-api-key") {
        return keygen::run(&args[1..]).await;
    }
    match config::top_level_metadata(&args) {
        Some("help") => {
            print!("{}", config::help_text());
            return Ok(());
        }
        Some("version") => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {}
    }
    let mut argv = vec!["discourse-mcp".to_string()];
    argv.extend(args.iter().cloned());
    let flags =
        Flags::try_parse_from(argv).map_err(|e| anyhow::anyhow!("{}", e.to_string().trim()))?;
    let (profile, profile_warning) = config::load_profile(flags.profile.as_deref())?;
    let cfg = config::merge(profile, flags)?;

    let logger = Arc::new(Logger::new(cfg.log_level));
    if let Some(w) = profile_warning {
        logger.info(&w);
    }
    let tls = match cfg.ca_cert.as_deref() {
        Some(path) => tls::TlsConfig::from_ca_file(path)?,
        None => tls::TlsConfig::default(),
    };
    for w in tls::native_root_warnings() {
        logger.info(&format!(
            "Warning: {w}; continuing with the bundled root certificates"
        ));
    }
    logger.debug(&format!(
        "TLS trust: bundled Mozilla roots plus {} root certificate(s) from the OS store/SSL_CERT_FILE/SSL_CERT_DIR{}",
        tls::native_root_count(),
        match tls.source() {
            Some(s) => format!(", {} extra root(s) from {s}", tls.extra_root_count()),
            None => String::new(),
        }
    ));
    if cfg.read_only == Some(false) {
        logger.info("Deprecated configuration: read_only=false is no longer required and has no effect; use allow_writes=true to enable mutation tools.");
    }
    logger.info(&format!(
        "Starting Discourse MCP v{}",
        env!("CARGO_PKG_VERSION")
    ));
    logger.debug(&format!("Config: {}", redacted_config(&cfg)));

    let site = Arc::new(SiteState::new(
        logger.clone(),
        cfg.timeout_ms,
        cfg.auth_pairs.clone(),
        tls,
    ));
    let mut hide_select_site = false;
    if let Some(s) = &cfg.site {
        let res: anyhow::Result<()> = async {
            let (base, client) = site.build_client(s)?;
            let about = client.get("/about.json").await?;
            let title = [
                js::path(&about, &["about", "title"]),
                js::get(&about, "title"),
            ]
            .into_iter()
            .flatten()
            .find(|v| js::truthy(v))
            .map(js::js_string)
            .unwrap_or_else(|| base.clone());
            site.select(&base)?;
            hide_select_site = true;
            logger.info(&format!("Tethered to site: {base} ({title})"));
            Ok(())
        }
        .await;
        if let Err(e) = res {
            anyhow::bail!("Failed to validate --site {s}: {e}");
        }
    }

    let opts = Options {
        allow_writes: cfg.allow_writes,
        tools_mode: cfg.tools_mode,
        toolsets: cfg.toolsets.clone(),
        hide_select_site,
        default_search_prefix: cfg.default_search.clone(),
        allowed_upload_paths: cfg.allowed_upload_paths.clone(),
        show_emails: cfg.show_emails,
        max_read_length: cfg.max_read_length,
    };
    let ctx = Arc::new(Ctx::new(site, logger.clone(), opts));
    catalog::log_registration(&ctx);
    if cfg.site.is_some() && cfg.tools_mode != ToolsMode::DiscourseApiOnly {
        remote::try_register(&ctx).await;
    }
    let server = server::DiscourseServer::new(ctx);

    match cfg.transport {
        Transport::Http => http_transport::serve(server, cfg.port, logger).await,
        Transport::Stdio => {
            let service = server.serve(rmcp::transport::stdio()).await?;
            tokio::select! {
                r = service.waiting() => { r?; }
                _ = shutdown_signal() => {}
            }
            Ok(())
        }
    }
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        let ts = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ");
        eprintln!("[{ts}] ERROR {e}");
        std::process::exit(1);
    }
}
