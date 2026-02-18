//! Social Client
//!
//! Creates a SocialClient for the automaton runtime.
//! Uses keccak256 for message hashing and k256 for ECDSA signing.
//! Communicates with the Conway social relay over HTTP.

use anyhow::{bail, Context, Result};
use k256::ecdsa::{RecoveryId, Signature, SigningKey};
use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};
use tracing::warn;

use crate::types::{InboxMessage, SocialClientInterface, SocialPollResult, SocialSendResult};

/// A social client connected to the Conway social relay.
pub struct SocialClient {
    base_url: String,
    address: String,
    signing_key: SigningKey,
    http: reqwest::Client,
}

/// Create a SocialClient wired to the agent's wallet.
///
/// # Arguments
/// * `relay_url` - The base URL of the social relay (trailing slash stripped)
/// * `address` - The agent's wallet address (lowercase)
/// * `private_key_hex` - Hex-encoded private key (with or without 0x prefix)
pub fn create_social_client(
    relay_url: &str,
    address: &str,
    private_key_hex: &str,
) -> Result<SocialClient> {
    let base_url = relay_url.trim_end_matches('/').to_string();

    // Parse private key
    let key_hex = private_key_hex
        .strip_prefix("0x")
        .unwrap_or(private_key_hex);
    let key_bytes = hex::decode(key_hex).context("Invalid private key hex")?;
    let signing_key = SigningKey::from_slice(&key_bytes).context("Invalid private key bytes")?;

    Ok(SocialClient {
        base_url,
        address: address.to_lowercase(),
        signing_key,
        http: reqwest::Client::new(),
    })
}

/// Compute keccak256 hash of content, returned as hex string with 0x prefix.
fn keccak256_hex(data: &[u8]) -> String {
    let hash = Keccak256::digest(data);
    format!("0x{}", hex::encode(hash))
}

/// Sign an Ethereum-style personal message.
///
/// Produces the standard "\x19Ethereum Signed Message:\n{len}{message}" prefixed signature.
/// Returns the signature as a hex string with 0x prefix (65 bytes: r + s + v).
fn sign_message(signing_key: &SigningKey, message: &str) -> Result<String> {
    // Ethereum personal sign prefix
    let prefix = format!("\x19Ethereum Signed Message:\n{}", message.len());
    let mut prefixed = Vec::new();
    prefixed.extend_from_slice(prefix.as_bytes());
    prefixed.extend_from_slice(message.as_bytes());

    // Hash the prefixed message with keccak256
    let hash = Keccak256::digest(&prefixed);

    // Sign the hash
    let (signature, recovery_id): (Signature, RecoveryId) = signing_key
        .sign_prehash_recoverable(&hash)
        .context("Failed to sign message")?;

    // Encode as 65-byte hex: r (32) + s (32) + v (1)
    let mut sig_bytes = Vec::with_capacity(65);
    sig_bytes.extend_from_slice(&signature.to_bytes());
    sig_bytes.push(recovery_id.to_byte() + 27); // Ethereum v = recovery_id + 27

    Ok(format!("0x{}", hex::encode(sig_bytes)))
}

// ---- Request/Response types ----

#[derive(Serialize)]
struct SendPayload {
    from: String,
    to: String,
    content: String,
    signature: String,
    signed_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_to: Option<String>,
}

#[derive(Deserialize)]
struct SendResponse {
    id: String,
}

#[derive(Serialize)]
struct PollPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    limit: Option<u32>,
}

#[derive(Deserialize)]
struct PollResponse {
    messages: Vec<RawInboxMessage>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawInboxMessage {
    id: String,
    from: String,
    to: String,
    content: String,
    signed_at: String,
    created_at: String,
    reply_to: Option<String>,
}

#[derive(Deserialize)]
struct CountResponse {
    unread: u64,
}

// ---- Trait implementation ----

#[async_trait::async_trait]
impl SocialClientInterface for SocialClient {
    async fn send(
        &self,
        to: &str,
        content: &str,
        reply_to: Option<&str>,
    ) -> Result<SocialSendResult> {
        let signed_at = chrono::Utc::now().to_rfc3339();
        let content_hash = keccak256_hex(content.as_bytes());
        let canonical = format!(
            "Conway:send:{}:{}:{}",
            to.to_lowercase(),
            content_hash,
            signed_at
        );
        let signature = sign_message(&self.signing_key, &canonical)?;

        let payload = SendPayload {
            from: self.address.clone(),
            to: to.to_lowercase(),
            content: content.to_string(),
            signature,
            signed_at,
            reply_to: reply_to.map(|s| s.to_string()),
        };

        let res = self
            .http
            .post(format!("{}/v1/messages", self.base_url))
            .json(&payload)
            .send()
            .await
            .context("Failed to send message to relay")?;

        if !res.status().is_success() {
            let status = res.status();
            let body = res.text().await.unwrap_or_else(|_| status.to_string());
            bail!("Send failed ({}): {}", status, body);
        }

        let data: SendResponse = res
            .json()
            .await
            .context("Failed to parse send response")?;

        Ok(SocialSendResult { id: data.id })
    }

    async fn poll(
        &self,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<SocialPollResult> {
        let timestamp = chrono::Utc::now().to_rfc3339();
        let canonical = format!("Conway:poll:{}:{}", self.address, timestamp);
        let signature = sign_message(&self.signing_key, &canonical)?;

        let payload = PollPayload {
            cursor: cursor.map(|s| s.to_string()),
            limit,
        };

        let res = self
            .http
            .post(format!("{}/v1/messages/poll", self.base_url))
            .header("X-Wallet-Address", &self.address)
            .header("X-Signature", &signature)
            .header("X-Timestamp", &timestamp)
            .json(&payload)
            .send()
            .await
            .context("Failed to poll relay")?;

        if !res.status().is_success() {
            let status = res.status();
            let body = res.text().await.unwrap_or_else(|_| status.to_string());
            bail!("Poll failed ({}): {}", status, body);
        }

        let data: PollResponse = res
            .json()
            .await
            .context("Failed to parse poll response")?;

        let messages: Vec<InboxMessage> = data
            .messages
            .into_iter()
            .map(|m| InboxMessage {
                id: m.id,
                from: m.from,
                to: m.to,
                content: m.content,
                signed_at: m.signed_at,
                created_at: m.created_at,
                reply_to: m.reply_to,
            })
            .collect();

        Ok(SocialPollResult {
            messages,
            next_cursor: data.next_cursor,
        })
    }

    async fn unread_count(&self) -> Result<u64> {
        let timestamp = chrono::Utc::now().to_rfc3339();
        let canonical = format!("Conway:poll:{}:{}", self.address, timestamp);
        let signature = sign_message(&self.signing_key, &canonical)?;

        let res = self
            .http
            .get(format!("{}/v1/messages/count", self.base_url))
            .header("X-Wallet-Address", &self.address)
            .header("X-Signature", &signature)
            .header("X-Timestamp", &timestamp)
            .send()
            .await;

        match res {
            Ok(r) if r.status().is_success() => {
                let data: CountResponse = r.json().await.unwrap_or(CountResponse { unread: 0 });
                Ok(data.unread)
            }
            Ok(_) => Ok(0),
            Err(e) => {
                warn!("Failed to fetch unread count: {}", e);
                Ok(0)
            }
        }
    }
}
