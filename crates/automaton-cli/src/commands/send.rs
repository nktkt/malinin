//! automaton-cli send <to-address> "message text"
//!
//! Send a message to an automaton or address via the social relay.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use reqwest::Client;

use automaton::config::load_config;

pub async fn run(to_address: &str, message: &str) -> Result<()> {
    // Load wallet
    let wallet_path = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("/root"))
        .join(".automaton")
        .join("wallet.json");

    if !wallet_path.exists() {
        println!("No wallet found at ~/.automaton/wallet.json");
        println!("Run: automaton --init");
        std::process::exit(1);
    }

    let wallet_data: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(&wallet_path).context("Failed to read wallet")?,
    )?;
    let address = wallet_data["address"]
        .as_str()
        .unwrap_or("")
        .to_string();

    // Load config for relay URL
    let config = load_config();
    let env_relay = std::env::var("SOCIAL_RELAY_URL").ok();
    let relay_url = config
        .as_ref()
        .and_then(|c| c.social_relay_url.as_deref())
        .or(env_relay.as_deref())
        .unwrap_or("https://social.conway.tech")
        .to_string();

    let http = Client::new();
    let body = serde_json::json!({
        "from": address,
        "to": to_address,
        "content": message,
        "signed_at": chrono::Utc::now().to_rfc3339(),
    });

    let resp = http
        .post(format!("{}/v1/messages", relay_url))
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .context("Failed to send message")?;

    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("Relay returned {}: {}", status, text);
    }

    let result: serde_json::Value = resp.json().await.unwrap_or_else(|_| serde_json::json!({}));
    let msg_id = result["id"].as_str().unwrap_or("n/a");

    println!("Message sent.");
    println!("  ID:    {}", msg_id);
    println!("  From:  {}", address);
    println!("  To:    {}", to_address);
    println!("  Relay: {}", relay_url);

    Ok(())
}
