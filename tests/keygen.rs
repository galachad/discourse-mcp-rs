//! `generate-user-api-key` device-authorization flow against a mock site that
//! encrypts the key with the RSA public key the CLI submits (OAEP/SHA-1).

mod common;

use std::process::Command;
use std::sync::{Arc, Mutex};

use rsa::pkcs8::DecodePublicKey;
use rsa::{Oaep, RsaPublicKey};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Option<(String, String)>>>);

struct DeviceStart(Shared);
impl Respond for DeviceStart {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(body["padding"], json!("oaep"));
        assert_eq!(body["client_id"], json!("discourse-mcp"));
        *self.0.0.lock().unwrap() = Some((
            body["public_key"].as_str().unwrap().to_string(),
            body["nonce"].as_str().unwrap().to_string(),
        ));
        ResponseTemplate::new(200).set_body_json(json!({
            "device_code": "a".repeat(64), "user_code": "ABCD-EFGH",
            "verification_uri": "https://forum.example/device", "expires_in": 30, "interval": 1
        }))
    }
}

struct Poll(Shared);
impl Respond for Poll {
    fn respond(&self, _req: &Request) -> ResponseTemplate {
        use base64::Engine;
        let (pem, nonce) = self
            .0
            .0
            .lock()
            .unwrap()
            .clone()
            .expect("device request first");
        let public = RsaPublicKey::from_public_key_pem(&pem).unwrap();
        let msg = json!({ "key": "USER-KEY", "nonce": nonce, "api": 4 }).to_string();
        let enc = public
            .encrypt(
                &mut rand_core::OsRng,
                Oaep::new::<sha1::Sha1>(),
                msg.as_bytes(),
            )
            .unwrap();
        ResponseTemplate::new(200)
            .set_body_json(json!({ "status": "authorized", "payload": base64::engine::general_purpose::STANDARD.encode(enc) }))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn device_flow_prints_auth_pair() {
    let site = MockServer::start().await;
    let shared = Shared::default();
    Mock::given(method("HEAD"))
        .and(path("/user-api-key/new"))
        .respond_with(ResponseTemplate::new(200).insert_header("Auth-Api-Device-Code", "true"))
        .mount(&site)
        .await;
    Mock::given(method("POST"))
        .and(path("/user-api-key/device.json"))
        .respond_with(DeviceStart(shared.clone()))
        .mount(&site)
        .await;
    Mock::given(method("POST"))
        .and(path("/user-api-key/device/poll.json"))
        .respond_with(Poll(shared))
        .mount(&site)
        .await;

    let uri = site.uri();
    let out = tokio::task::spawn_blocking(move || {
        Command::new(common::BIN)
            .args(["generate-user-api-key", "--site", &uri])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let printed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        printed,
        json!({ "site": site.uri(), "user_api_key": "USER-KEY", "user_api_client_id": "discourse-mcp" })
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("ABCD-EFGH"), "{stderr}");
}

#[tokio::test(flavor = "multi_thread")]
async fn usage_without_site_exits_1() {
    let out = Command::new(common::BIN)
        .args(["generate-user-api-key"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("Usage: discourse-mcp generate-user-api-key")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_payload_with_wrong_key_fails_cleanly() {
    let site = MockServer::start().await;
    let uri = site.uri();
    let out = tokio::task::spawn_blocking(move || {
        Command::new(common::BIN)
            .args(["generate-user-api-key", "--site", &uri, "--payload", "AAAA"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("does not support device authorization"),
        "{stderr}"
    );
    assert!(
        stderr.contains("❌ Error: Failed to decrypt payload"),
        "{stderr}"
    );
}
