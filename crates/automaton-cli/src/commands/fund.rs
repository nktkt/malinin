//! automaton-cli fund <amount> [--to 0x...]
//!
//! Transfer Conway credits using the configured Conway API key.

use anyhow::Result;
use reqwest::Client;

use automaton::config::load_config;

pub async fn run(amount: &str, to: Option<&str>) -> Result<()> {
    let config = match load_config() {
        Some(c) => c,
        None => {
            println!("No automaton configuration found.");
            std::process::exit(1);
        }
    };

    if config.conway_api_key.is_empty() {
        println!("No Conway API key found in automaton config.");
        std::process::exit(1);
    }

    let amount_cents = parse_amount_to_cents(amount);
    if amount_cents <= 0 {
        println!("Invalid amount: {}", amount);
        std::process::exit(1);
    }

    let destination = to.unwrap_or(&config.wallet_address);
    let api_url = if config.conway_api_url.is_empty() {
        "https://api.conway.tech".to_string()
    } else {
        config.conway_api_url.clone()
    };

    let payload = serde_json::json!({
        "to_address": destination,
        "amount_cents": amount_cents,
        "note": format!("fund via automaton-cli ({})", config.name),
    });

    let http = Client::new();
    let paths = ["/v1/credits/transfer", "/v1/credits/transfers"];
    let mut success: Option<serde_json::Value> = None;
    let mut last_error = String::new();

    for path in &paths {
        let url = format!("{}{}", api_url, path);
        let resp = http
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Authorization", &config.conway_api_key)
            .json(&payload)
            .send()
            .await;

        let resp = match resp {
            Ok(r) => r,
            Err(e) => {
                last_error = e.to_string();
                continue;
            }
        };

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            last_error = format!("{}: {}", status, text);
            if status == 404 {
                continue;
            }
            println!("Credit transfer failed ({}): {}", path, last_error);
            std::process::exit(1);
        }

        success = resp.json().await.ok();
        break;
    }

    let data = match success {
        Some(d) => d,
        None => {
            println!(
                "Credit transfer failed: {}",
                if last_error.is_empty() {
                    "unknown error"
                } else {
                    &last_error
                }
            );
            std::process::exit(1);
        }
    };

    let transfer_id = data["transfer_id"]
        .as_str()
        .or_else(|| data["id"].as_str())
        .unwrap_or("n/a");
    let status = data["status"].as_str().unwrap_or("submitted");
    let balance_after = data["balance_after_cents"]
        .as_i64()
        .or_else(|| data["new_balance_cents"].as_i64());

    println!(
        r#"
Transfer submitted.
From key:  {}
To:        {}
Amount:    ${:.2} ({} cents)
Status:    {}
Transfer:  {}"#,
        mask_key(&config.conway_api_key),
        destination,
        amount_cents as f64 / 100.0,
        amount_cents,
        status,
        transfer_id,
    );

    if let Some(bal) = balance_after {
        println!(
            "Balance:   ${:.2} after transfer",
            bal as f64 / 100.0
        );
    }
    println!();

    Ok(())
}

fn parse_amount_to_cents(raw: &str) -> i64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0;
    }

    // If user provides integer >= 100, treat as cents
    if let Ok(n) = trimmed.parse::<i64>() {
        if n >= 100 {
            return n;
        }
    }

    match trimmed.parse::<f64>() {
        Ok(dollars) if dollars.is_finite() => (dollars * 100.0).round() as i64,
        _ => 0,
    }
}

fn mask_key(key: &str) -> String {
    if key.len() < 8 {
        return "***".to_string();
    }
    format!("{}...{}", &key[..4], &key[key.len() - 4..])
}
