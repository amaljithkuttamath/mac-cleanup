use crate::Engine;
use macctl_core::*;
use macctl_store::Store;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Provider {
    Google,
    Microsoft,
    Dropbox,
}
impl Provider {
    fn key(&self) -> &str {
        match self {
            Self::Google => "google",
            Self::Microsoft => "microsoft",
            Self::Dropbox => "dropbox",
        }
    }
}
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Configure {
    provider: Provider,
    public_client_id: String,
    redirect_uri: Option<String>,
}
pub(crate) fn configure(engine: &Engine, params: Value) -> Result<Value> {
    let p: Configure = decode(params)?;
    if p.public_client_id.is_empty()
        || p.public_client_id.len() > 512
        || !p
            .public_client_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
    {
        return Err(ApiError::invalid(
            "public_client_id must contain 1..512 ASCII letters, digits, dots, underscores or hyphens; never provide a client secret or token",
        ));
    }
    if let Some(uri) = &p.redirect_uri
        && (uri.len() > 256
            || uri.contains(['\r', '\n', '@', '#', '?'])
            || !(uri.starts_with("http://127.0.0.1:")
                || uri.starts_with("http://localhost:")
                || uri.starts_with("https://")))
    {
        return Err(ApiError::invalid(
            "redirect_uri must be an HTTPS or loopback callback without credentials, fragments or query parameters",
        ));
    }
    let key = p.provider.key().to_owned();
    let value = serde_json::to_value(p).map_err(|e| ApiError::invalid(e.to_string()))?;
    Store::open(engine.state_dir())?.save_setting(&format!("integration.{key}"), &value)?;
    Ok(
        json!({"provider":key,"setup":"configuration_saved","connected":false,"configuration":value,"next_step":"OAuth authorization and provider adapter acceptance are still required. No token is stored and no account has been connected."}),
    )
}
pub(crate) fn status(engine: &Engine, params: Value) -> Result<Value> {
    let _: Empty = decode(params)?;
    let store = Store::open(engine.state_dir())?;
    let mut items = Vec::new();
    for (provider, features) in [
        ("google", vec!["Gmail cleanup", "Google Drive"]),
        ("microsoft", vec!["OneDrive"]),
        ("dropbox", vec!["Dropbox"]),
    ] {
        let config = store.setting(&format!("integration.{provider}"))?;
        items.push(json!({"id":provider,"name":provider,"features":features,"setup":if config.is_some(){"configuration_saved"}else{"setup_required"},"configuration":config,"connected":false,"availability":"setup_only","reason":"Account authorization or release credentials are not configured. This setup record does not activate the integration."}));
    }
    items.push(json!({"id":"release","name":"Developer ID distribution","features":["Developer ID signing","Notarization"],"setup":"setup_required","connected":false,"availability":"setup_only","reason":"Local builds are ad-hoc signed by default. Configure an installed Developer ID Application identity with MACCTL_SIGNING_IDENTITY when building; notarization uses an existing Keychain profile through MACCTL_NOTARY_PROFILE. No credentials are stored by this API.","instructions":"docs/integration-setup.md","build_script":"scripts/build-app.sh","notarize_script":"scripts/notarize-app.sh"}));
    let scanner = ["/opt/homebrew/bin/clamscan", "/usr/local/bin/clamscan"]
        .into_iter()
        .find(|p| std::path::Path::new(p).is_file());
    items.push(json!({"id":"clamav","name":"ClamAV","availability":if scanner.is_some(){"installed"}else{"dependency_missing"},"executable":scanner,"definition_status":"checked_by_scan_version","scope":"On-demand scans only; no real-time protection service installed"}));
    Ok(
        json!({"items":items,"secrets":"No access tokens or client secrets accepted by this setup API","oauth_storage_requirement":"Future account tokens must use macOS Keychain","automatic_network_access":false}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn setup_roundtrip_never_claims_connection_or_accepts_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let e = Engine::new(dir.path().join("state"));
        assert!(configure(&e,json!({"provider":"google","public_client_id":"123.apps.googleusercontent.com","client_secret":"secret"})).is_err());
        assert!(
            configure(
                &e,
                json!({"provider":"release","public_client_id":"not-an-oauth-provider"})
            )
            .is_err()
        );
        let v=configure(&e,json!({"provider":"google","public_client_id":"123.apps.googleusercontent.com","redirect_uri":"http://127.0.0.1:4545/callback"})).unwrap();
        assert_eq!(v["connected"], false);
        let v = status(&e, json!({})).unwrap();
        assert_eq!(v["items"][0]["setup"], "configuration_saved");
        assert_eq!(v["items"][0]["connected"], false);
        assert!(configure(&e,json!({"provider":"google","public_client_id":"id","redirect_uri":"http://public.example/callback"})).is_err());
    }
}
