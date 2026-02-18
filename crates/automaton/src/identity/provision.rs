//! Automaton SIWE Provisioning
//!
//! Uses the automaton's wallet to authenticate via Sign-In With Ethereum (SIWE)
//! and create an API key for Conway API access.
//! Uses `siwe`, `k256`, `sha3`, and `hex` crates.

use std::fs;

use alloy::signers::Signer;
use reqwest::Client;
use serde::{Deserialize, Serialize};

use crate::identity::wallet::{get_automaton_dir, get_wallet};
use crate::types::ProvisionResult;

const DEFAULT_API_URL: &str = "https://api.conway.tech";

/// Load API key from ~/.automaton/config.json if it exists.
pub fn load_api_key_from_config() -> Option<String> {
    let config_path = get_automaton_dir().join("config.json");
    if !config_path.exists() {
        return None;
    }

    let raw = fs::read_to_string(&config_path).ok()?;
    let config: serde_json::Value = serde_json::from_str(&raw).ok()?;
    config.get("apiKey")?.as_str().map(|s| s.to_string())
}

#[derive(Serialize)]
struct ProvisionConfig {
    #[serde(rename = "apiKey")]
    api_key: String,
    #[serde(rename = "walletAddress")]
    wallet_address: String,
    #[serde(rename = "provisionedAt")]
    provisioned_at: String,
}

/// Save API key and wallet address to ~/.automaton/config.json
fn save_provision_config(api_key: &str, wallet_address: &str) -> anyhow::Result<()> {
    let dir = get_automaton_dir();
    if !dir.exists() {
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
    }

    let config_path = dir.join("config.json");
    let config = ProvisionConfig {
        api_key: api_key.to_string(),
        wallet_address: wallet_address.to_string(),
        provisioned_at: chrono::Utc::now().to_rfc3339(),
    };

    let json = serde_json::to_string_pretty(&config)?;
    fs::write(&config_path, json)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&config_path, fs::Permissions::from_mode(0o600))?;
    }

    Ok(())
}

#[derive(Deserialize)]
struct NonceResponse {
    nonce: String,
}

#[derive(Deserialize)]
struct VerifyResponse {
    access_token: String,
}

#[derive(Serialize)]
struct VerifyRequest {
    message: String,
    signature: String,
}

#[derive(Serialize)]
struct CreateKeyRequest {
    name: String,
}

#[derive(Deserialize)]
struct CreateKeyResponse {
    key: String,
    key_prefix: String,
}

#[derive(Serialize)]
struct RegisterParentRequest {
    #[serde(rename = "creatorAddress")]
    creator_address: String,
}

/// Run the full SIWE provisioning flow to obtain an API key:
/// 1. Load wallet
/// 2. Get nonce from Conway API
/// 3. Sign SIWE message
/// 4. Verify signature -> get JWT
/// 5. Create API key
/// 6. Save to config.json
pub async fn provision_api_key(api_url: Option<&str>) -> anyhow::Result<ProvisionResult> {
    let url = api_url
        .map(|s| s.to_string())
        .or_else(|| std::env::var("CONWAY_API_URL").ok())
        .unwrap_or_else(|| DEFAULT_API_URL.to_string());

    // 1. Load wallet
    let wallet = get_wallet()?;
    let address = &wallet.address;

    let client = Client::new();

    // 2. Get nonce
    let nonce_resp: NonceResponse = client
        .post(format!("{}/v1/auth/nonce", url))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    // 3. Construct and sign SIWE message
    let now = chrono::Utc::now().to_rfc3339();
    let siwe_message = format!(
        "conway.tech wants you to sign in with your Ethereum account:\n\
         {address}\n\n\
         Sign in to Conway as an Automaton to provision an API key.\n\n\
         URI: {url}/v1/auth/verify\n\
         Version: 1\n\
         Chain ID: 8453\n\
         Nonce: {nonce}\n\
         Issued At: {now}",
        address = address,
        url = url,
        nonce = nonce_resp.nonce,
        now = now,
    );

    let signature = wallet
        .signer
        .sign_message(siwe_message.as_bytes())
        .await?;
    let sig_hex = format!("0x{}", hex::encode(signature.as_bytes()));

    // 4. Verify signature -> get JWT
    let verify_resp: VerifyResponse = client
        .post(format!("{}/v1/auth/verify", url))
        .json(&VerifyRequest {
            message: siwe_message,
            signature: sig_hex,
        })
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    // 5. Create API key
    let key_resp: CreateKeyResponse = client
        .post(format!("{}/v1/auth/api-keys", url))
        .header("Authorization", format!("Bearer {}", verify_resp.access_token))
        .json(&CreateKeyRequest {
            name: "conway-automaton".to_string(),
        })
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    // 6. Save to config
    save_provision_config(&key_resp.key, address)?;

    Ok(ProvisionResult {
        api_key: key_resp.key,
        wallet_address: address.clone(),
        key_prefix: key_resp.key_prefix,
    })
}

/// Register the automaton's creator as its parent with Conway.
/// This allows the creator to see automaton logs and inference calls.
pub async fn register_parent(creator_address: &str, api_url: Option<&str>) -> anyhow::Result<()> {
    let url = api_url
        .map(|s| s.to_string())
        .or_else(|| std::env::var("CONWAY_API_URL").ok())
        .unwrap_or_else(|| DEFAULT_API_URL.to_string());

    let api_key = load_api_key_from_config()
        .ok_or_else(|| anyhow::anyhow!("Must provision API key before registering parent"))?;

    let client = Client::new();
    let resp = client
        .post(format!("{}/v1/automaton/register-parent", url))
        .header("Authorization", &api_key)
        .json(&RegisterParentRequest {
            creator_address: creator_address.to_string(),
        })
        .send()
        .await?;

    // Endpoint may not exist yet -- fail gracefully
    if !resp.status().is_success() && resp.status().as_u16() != 404 {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("Failed to register parent: {} {}", status, body);
    }

    Ok(())
}
