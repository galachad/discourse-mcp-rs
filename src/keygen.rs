//! `generate-user-api-key` subcommand (src/user-api-key-generator.ts): RSA key
//! pair, device authorization flow when the site supports it, otherwise the
//! legacy browser flow with a pasted PKCS#1-encrypted payload.

use std::io::Write;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use rsa::pkcs8::{EncodePublicKey, LineEnding};
use rsa::{Oaep, Pkcs1v15Encrypt, RsaPrivateKey, RsaPublicKey};
use serde_json::{Value, json};

const DEFAULT_APPLICATION_NAME: &str = "Discourse MCP";
const DEFAULT_CLIENT_ID: &str = "discourse-mcp";
const DEFAULT_SCOPES: &str = "read,write";
const DEVICE_AUTH_HEADER: &str = "Auth-Api-Device-Code";

const USAGE: &str = "
Usage: discourse-mcp generate-user-api-key [options]

Options:
  --site <url>              Discourse site URL (required)
  --scopes <scopes>         Comma-separated scopes (default: read,write)
  --application-name <name> Application name (default: Discourse MCP)
  --client-id <id>          Client ID (default: discourse-mcp)
  --nonce <nonce>           Nonce for request (default: random)
  --payload <payload>       Use a legacy encrypted payload directly
  --save-to <file>          Save to profile file instead of printing
  --ca_cert <path>          PEM bundle of extra trusted root certificates
                            (default: DISCOURSE_MCP_CA_CERT environment variable)
  --help, -h                Show this help message

Examples:
  discourse-mcp generate-user-api-key --site https://discourse.example.com
  discourse-mcp generate-user-api-key --site https://discourse.example.com --save-to profile.json
";

#[derive(Debug, Default, Clone)]
pub struct Options {
    pub site: String,
    pub scopes: Option<String>,
    pub application_name: Option<String>,
    pub client_id: Option<String>,
    pub nonce: Option<String>,
    pub payload: Option<String>,
    pub save_to: Option<String>,
    pub ca_cert: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeviceAuthorization {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_with_request: Option<String>,
    pub expires_in: f64,
    pub interval: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Padding {
    Pkcs1,
    Oaep,
}

/// Parse the subcommand's arguments like the original's `parseArgs(..., { rawStrings: true })`.
/// Returns `None` when help was requested.
fn parse(args: &[String]) -> Option<Options> {
    let mut o = Options::default();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "-h" {
            return None;
        }
        if let Some(rest) = arg.strip_prefix("--") {
            let (key, val) = match rest.split_once('=') {
                Some((k, v)) => (k.to_string(), Some(v.to_string())),
                None => match args.get(i + 1) {
                    Some(n) if !n.is_empty() && !n.starts_with("--") => {
                        i += 1;
                        (rest.to_string(), Some(n.clone()))
                    }
                    _ => (rest.to_string(), None),
                },
            };
            match key.as_str() {
                "help" | "h" => return None,
                "site" => o.site = val.unwrap_or_default(),
                "scopes" => o.scopes = val,
                "application-name" => o.application_name = val,
                "client-id" => o.client_id = val,
                "nonce" => o.nonce = val,
                "payload" => o.payload = val,
                "save-to" => o.save_to = val,
                "ca_cert" | "ca-cert" => o.ca_cert = val,
                _ => {}
            }
        }
        i += 1;
    }
    Some(o)
}

fn or_default<'a>(v: &'a Option<String>, d: &'a str) -> &'a str {
    v.as_deref().filter(|s| !s.is_empty()).unwrap_or(d)
}

fn site_url(site: &str, path: &str) -> anyhow::Result<url::Url> {
    let s = format!("{}{path}", site.trim_end_matches('/'));
    url::Url::parse(&s).map_err(|_| anyhow!("Invalid URL"))
}

pub fn build_authorization_url(
    o: &Options,
    public_key: &str,
    nonce: &str,
) -> anyhow::Result<String> {
    let mut url = site_url(&o.site, "/user-api-key/new")?;
    url.query_pairs_mut()
        .clear()
        .append_pair(
            "application_name",
            or_default(&o.application_name, DEFAULT_APPLICATION_NAME),
        )
        .append_pair("client_id", or_default(&o.client_id, DEFAULT_CLIENT_ID))
        .append_pair("scopes", or_default(&o.scopes, DEFAULT_SCOPES))
        .append_pair("public_key", public_key)
        .append_pair("nonce", nonce);
    Ok(url.to_string())
}

/// Node's `Buffer.from(s, "base64")`: tolerant of whitespace, padding and URL-safe characters.
fn lenient_base64(s: &str) -> Vec<u8> {
    use base64::Engine;
    let cleaned: String = s
        .chars()
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            c => c,
        })
        .take_while(|c| *c != '=')
        .filter(|c| c.is_ascii_alphanumeric() || *c == '+' || *c == '/')
        .collect();
    let cfg = base64::engine::GeneralPurposeConfig::new()
        .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true);
    let engine = base64::engine::GeneralPurpose::new(&base64::alphabet::STANDARD, cfg);
    let usable = cleaned.len() - if cleaned.len() % 4 == 1 { 1 } else { 0 };
    engine.decode(&cleaned[..usable]).unwrap_or_default()
}

pub fn decrypt_payload(
    encrypted: &str,
    key: &RsaPrivateKey,
    padding: Padding,
) -> anyhow::Result<(String, String)> {
    let inner = || -> anyhow::Result<(String, String)> {
        let buf = lenient_base64(encrypted);
        let plain = match padding {
            Padding::Oaep => key.decrypt(Oaep::new::<sha1::Sha1>(), &buf),
            Padding::Pkcs1 => key.decrypt(Pkcs1v15Encrypt, &buf),
        }
        .map_err(|e| anyhow!("{e}"))?;
        let v: Value = serde_json::from_slice(&plain).map_err(|e| anyhow!("{e}"))?;
        let k = match v.get("key") {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            _ => bail!("missing 'key' field"),
        };
        let nonce = match v.get("nonce") {
            Some(Value::String(s)) => s.clone(),
            _ => bail!("missing 'nonce' field"),
        };
        Ok((k, nonce))
    };
    inner().map_err(|e| anyhow!("Failed to decrypt payload: {e}"))
}

async fn response_error(res: reqwest::Response) -> anyhow::Error {
    let status = res.status().as_u16();
    let body = res.text().await.unwrap_or_default();
    let detail = if body.is_empty() {
        String::new()
    } else {
        format!(": {body}")
    };
    anyhow!("Request failed with HTTP {status}{detail}")
}

fn http(tls: &crate::tls::TlsConfig) -> anyhow::Result<reqwest::Client> {
    Ok(tls.client_builder().build()?)
}

pub async fn supports_device_authorization(
    client: &reqwest::Client,
    site: &str,
) -> anyhow::Result<bool> {
    let res = client
        .head(site_url(site, "/user-api-key/new")?)
        .send()
        .await?;
    let status = res.status().as_u16();
    if status == 404 || status == 405 {
        return Ok(false);
    }
    if !res.status().is_success() {
        return Err(response_error(res).await);
    }
    Ok(res
        .headers()
        .get(DEVICE_AUTH_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_lowercase() == "true"))
}

fn can_parse(v: &Value) -> bool {
    v.as_str().is_some_and(|s| url::Url::parse(s).is_ok())
}

pub async fn create_device_authorization(
    client: &reqwest::Client,
    o: &Options,
    public_key: &str,
    nonce: &str,
) -> anyhow::Result<DeviceAuthorization> {
    let res = client
        .post(site_url(&o.site, "/user-api-key/device.json")?)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "application_name": or_default(&o.application_name, DEFAULT_APPLICATION_NAME),
                "client_id": or_default(&o.client_id, DEFAULT_CLIENT_ID),
                "scopes": or_default(&o.scopes, DEFAULT_SCOPES),
                "public_key": public_key,
                "nonce": nonce,
                "padding": "oaep",
            })
            .to_string(),
        )
        .send()
        .await?;
    if !res.status().is_success() {
        return Err(response_error(res).await);
    }
    let body: Value = serde_json::from_str(&res.text().await?)?;
    let device_re = regex::Regex::new(r"(?i)^[a-f\d]{64}$").unwrap();
    let user_re = regex::Regex::new(r"^[A-Z2-9]{4}-[A-Z2-9]{4}$").unwrap();
    let positive = |k: &str| {
        body.get(k)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n > 0.0)
    };
    let with_request = body.get("verification_uri_with_request");
    let valid = body
        .get("device_code")
        .and_then(Value::as_str)
        .is_some_and(|s| device_re.is_match(s))
        && body
            .get("user_code")
            .and_then(Value::as_str)
            .is_some_and(|s| user_re.is_match(s))
        && body.get("verification_uri").is_some_and(can_parse)
        && with_request.is_none_or(can_parse)
        && positive("expires_in").is_some()
        && positive("interval").is_some();
    if !valid {
        bail!("Invalid device authorization response");
    }
    Ok(DeviceAuthorization {
        device_code: body["device_code"].as_str().unwrap().to_string(),
        user_code: body["user_code"].as_str().unwrap().to_string(),
        verification_uri: body["verification_uri"].as_str().unwrap().to_string(),
        verification_uri_with_request: with_request.and_then(Value::as_str).map(str::to_string),
        expires_in: positive("expires_in").unwrap(),
        interval: positive("interval").unwrap(),
    })
}

pub async fn poll_device_authorization(
    client: &reqwest::Client,
    site: &str,
    auth: &DeviceAuthorization,
) -> anyhow::Result<String> {
    let deadline = Instant::now() + Duration::from_secs_f64(auth.expires_in);
    let interval = Duration::from_secs_f64(auth.interval.max(1.0));
    while Instant::now() < deadline {
        let res = client
            .post(site_url(site, "/user-api-key/device/poll.json")?)
            .header("Content-Type", "application/json")
            .body(json!({ "device_code": auth.device_code }).to_string())
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(response_error(res).await);
        }
        let body: Value = serde_json::from_str(&res.text().await?)?;
        match body.get("status").and_then(Value::as_str) {
            Some("authorization_pending") => tokio::time::sleep(interval).await,
            Some("authorized") => {
                return match body.get("payload") {
                    Some(Value::String(p)) if !p.is_empty() => Ok(p.clone()),
                    _ => Err(anyhow!("Invalid authorized response: missing payload")),
                };
            }
            Some("access_denied") => bail!("The authorization request was denied"),
            Some("expired_token") => bail!("The authorization request expired"),
            _ => {
                let s = match body.get("status") {
                    None => "undefined".to_string(),
                    Some(v) => crate::js::js_string(v),
                };
                bail!("Unexpected device authorization status: {s}")
            }
        }
    }
    bail!("Timed out waiting for authorization")
}

fn prompt(question: &str) -> String {
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    line.trim().to_string()
}

pub fn save_to_profile(path: &str, site: &str, key: &str, client_id: &str) -> anyhow::Result<()> {
    let mut profile = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| crate::js::json_parse(&t))
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let pairs = match profile.get("auth_pairs") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => vec![],
        Some(Value::Array(a)) => a.clone(),
        Some(_) => bail!("profile.auth_pairs.filter is not a function"),
    };
    let mut pairs: Vec<Value> = pairs
        .into_iter()
        .filter(|p| p.get("site").and_then(Value::as_str) != Some(site))
        .collect();
    pairs.push(json!({ "site": site, "user_api_key": key, "user_api_client_id": client_id }));
    profile["auth_pairs"] = Value::Array(pairs);
    std::fs::write(path, serde_json::to_string_pretty(&profile)?)?;
    Ok(())
}

pub fn generate_key_pair() -> anyhow::Result<(String, RsaPrivateKey)> {
    let mut rng = rand_core::OsRng;
    let private = RsaPrivateKey::new(&mut rng, 2048)?;
    let public = RsaPublicKey::from(&private).to_public_key_pem(LineEnding::LF)?;
    Ok((public, private))
}

async fn generate(o: Options) -> anyhow::Result<()> {
    eprintln!("\n🔑 Discourse User API Key Generator\n");
    eprintln!("Site: {}", o.site);
    eprintln!("Scopes: {}\n", or_default(&o.scopes, DEFAULT_SCOPES));
    eprintln!("Generating RSA key pair...");
    let (public_key, private_key) = generate_key_pair()?;
    let nonce = match o.nonce.as_deref().filter(|n| !n.is_empty()) {
        Some(n) => n.to_string(),
        None => rand::random::<[u8; 32]>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    };
    eprintln!("✓ Key pair generated\n");
    let ca = o
        .ca_cert
        .clone()
        .or_else(|| std::env::var(crate::tls::CA_CERT_ENV).ok())
        .filter(|s| !s.trim().is_empty());
    let tls = match ca.as_deref() {
        Some(path) => crate::tls::TlsConfig::from_ca_file(path)?,
        None => crate::tls::TlsConfig::default(),
    };
    let client = http(&tls)?;
    let use_payload = o.payload.as_deref().is_some_and(|p| !p.is_empty());
    let (encrypted, padding) =
        if !use_payload && supports_device_authorization(&client, &o.site).await? {
            eprintln!("Requesting device authorization...");
            let auth = create_device_authorization(&client, &o, &public_key, &nonce).await?;
            let uri = auth
                .verification_uri_with_request
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or(auth.verification_uri.clone());
            eprintln!("\nOpen this URL in your browser:\n");
            eprintln!("{uri}");
            eprintln!("\nEnter this code when prompted: {}", auth.user_code);
            eprintln!("\nWaiting for authorization...");
            (
                poll_device_authorization(&client, &o.site, &auth).await?,
                Padding::Oaep,
            )
        } else {
            let auth_url = build_authorization_url(&o, &public_key, &nonce)?;
            eprintln!("This Discourse site does not support device authorization.");
            eprintln!("Please visit this URL to authorize the application:\n");
            eprintln!("{auth_url}");
            eprintln!();
            let payload = match o.payload.clone().filter(|p| !p.is_empty()) {
                Some(p) => p,
                None => {
                    eprintln!(
                        "After authorizing, copy the encrypted payload displayed by Discourse.\n"
                    );
                    let p = prompt("Paste the encrypted payload here: ");
                    if p.is_empty() {
                        bail!("No payload provided");
                    }
                    p
                }
            };
            (payload, Padding::Pkcs1)
        };
    eprintln!("\nDecrypting payload...");
    let (key, got_nonce) = decrypt_payload(&encrypted, &private_key, padding)?;
    if got_nonce != nonce {
        bail!("Invalid response: nonce did not match the authorization request");
    }
    eprintln!("✓ User API Key retrieved successfully\n");
    let client_id = or_default(&o.client_id, DEFAULT_CLIENT_ID).to_string();
    if let Some(path) = o.save_to.as_deref().filter(|p| !p.is_empty()) {
        save_to_profile(path, &o.site, &key, &client_id)?;
        eprintln!("✓ Saved to profile: {path}\n");
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "success": true, "profile": path }))?
        );
    } else {
        eprintln!("Add this to your auth_pairs configuration:\n");
        println!(
            "{}",
            serde_json::to_string_pretty(
                &json!({ "site": o.site, "user_api_key": key, "user_api_client_id": client_id })
            )?
        );
        eprintln!("\nOr use --save-to <profile.json> to save automatically.");
    }
    Ok(())
}

pub async fn run(args: &[String]) -> anyhow::Result<()> {
    let opts = match parse(args) {
        Some(o) if !o.site.is_empty() => o,
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(1);
        }
    };
    if let Err(e) = generate(opts).await {
        eprintln!("\n❌ Error: {e}");
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    fn key() -> (String, RsaPrivateKey) {
        generate_key_pair().unwrap()
    }

    #[test]
    fn parses_flags_and_help() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let o = parse(&a(&[
            "--site",
            "https://x",
            "--nonce=007",
            "--client-id",
            "c",
            "--save-to",
            "p.json",
        ]))
        .unwrap();
        assert_eq!(o.site, "https://x");
        assert_eq!(o.nonce.as_deref(), Some("007"));
        assert_eq!(o.client_id.as_deref(), Some("c"));
        assert_eq!(o.save_to.as_deref(), Some("p.json"));
        assert!(parse(&a(&["--site", "https://x", "-h"])).is_none());
        assert!(parse(&a(&["--help"])).is_none());
    }

    #[test]
    fn authorization_url_has_defaults() {
        let o = Options {
            site: "https://forum.example.com//".into(),
            ..Default::default()
        };
        let u = build_authorization_url(&o, "PUB KEY", "n1").unwrap();
        assert_eq!(
            u,
            "https://forum.example.com/user-api-key/new?application_name=Discourse+MCP&client_id=discourse-mcp&scopes=read%2Cwrite&public_key=PUB+KEY&nonce=n1"
        );
    }

    #[test]
    fn decrypts_pkcs1_and_oaep_payloads() {
        let (_, private) = key();
        let public = RsaPublicKey::from(&private);
        let msg = br#"{"key":"abc","nonce":"n","push":false,"api":4}"#;
        let mut rng = rand_core::OsRng;
        let p1 = public.encrypt(&mut rng, Pkcs1v15Encrypt, msg).unwrap();
        let p2 = public
            .encrypt(&mut rng, Oaep::new::<sha1::Sha1>(), msg)
            .unwrap();
        let b = |v: &[u8]| base64::engine::general_purpose::STANDARD.encode(v);
        assert_eq!(
            decrypt_payload(&b(&p1), &private, Padding::Pkcs1).unwrap(),
            ("abc".into(), "n".into())
        );
        let with_ws = format!("{}\n", b(&p2));
        assert_eq!(
            decrypt_payload(&with_ws, &private, Padding::Oaep).unwrap(),
            ("abc".into(), "n".into())
        );
        let err = decrypt_payload(&b(&p1), &private, Padding::Oaep)
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("Failed to decrypt payload: "), "{err}");
        let nokey = public
            .encrypt(&mut rng, Pkcs1v15Encrypt, br#"{"nonce":"n"}"#)
            .unwrap();
        assert_eq!(
            decrypt_payload(&b(&nokey), &private, Padding::Pkcs1)
                .unwrap_err()
                .to_string(),
            "Failed to decrypt payload: missing 'key' field"
        );
    }

    #[test]
    fn saves_profile_replacing_site_entry() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("profile.json");
        std::fs::write(&p, r#"{"read_only":false,"auth_pairs":[{"site":"https://a","api_key":"k"},{"site":"https://b"}]}"#).unwrap();
        save_to_profile(p.to_str().unwrap(), "https://a", "UK", "cid").unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["read_only"], json!(false));
        assert_eq!(
            v["auth_pairs"],
            json!([{"site":"https://b"},{"site":"https://a","user_api_key":"UK","user_api_client_id":"cid"}])
        );
    }
}
