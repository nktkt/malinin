//! x402 Payment Protocol
//!
//! Enables the automaton to make USDC micropayments via HTTP 402.
//! Uses `alloy` crate for Ethereum operations including EIP-712 signing.

use std::collections::HashMap;
use std::sync::OnceLock;

use alloy::primitives::{Address, U256};
use anyhow::Result;
use base64::Engine;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// USDC contract addresses by chain.
pub fn usdc_addresses() -> &'static HashMap<&'static str, &'static str> {
    static ADDRS: OnceLock<HashMap<&str, &str>> = OnceLock::new();
    ADDRS.get_or_init(|| {
        let mut m = HashMap::new();
        m.insert(
            "eip155:8453",
            "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
        ); // Base mainnet
        m.insert(
            "eip155:84532",
            "0x036CbD53842c5426634e7929541eC2318f3dCF7e",
        ); // Base Sepolia
        m
    })
}

/// Chain IDs by network identifier.
pub fn chain_ids() -> &'static HashMap<&'static str, u64> {
    static CHAINS: OnceLock<HashMap<&str, u64>> = OnceLock::new();
    CHAINS.get_or_init(|| {
        let mut m = HashMap::new();
        m.insert("eip155:8453", 8453u64); // Base mainnet
        m.insert("eip155:84532", 84532u64); // Base Sepolia
        m
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentRequirement {
    pub scheme: String,
    pub network: String,
    pub max_amount_required: String,
    pub pay_to_address: String,
    pub required_deadline_seconds: u64,
    pub usdc_address: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct X402PaymentResult {
    pub success: bool,
    pub response: Option<Value>,
    pub error: Option<String>,
}

/// Get the USDC balance for the automaton's wallet on a given network.
pub async fn get_usdc_balance(address: &str, network: Option<&str>) -> Result<f64> {
    let network = network.unwrap_or("eip155:8453");
    let chain_id = match chain_ids().get(network) {
        Some(id) => *id,
        None => return Ok(0.0),
    };
    let usdc_addr = match usdc_addresses().get(network) {
        Some(a) => *a,
        None => return Ok(0.0),
    };

    // Build balanceOf call data: 0x70a08231 + padded address
    let addr_clean = address.strip_prefix("0x").unwrap_or(address);
    let call_data = format!("0x70a08231{:0>64}", addr_clean);

    // Use a public RPC for Base
    let rpc_url = if chain_id == 84532 {
        "https://sepolia.base.org"
    } else {
        "https://mainnet.base.org"
    };

    let client = Client::new();
    let resp = client
        .post(rpc_url)
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "method": "eth_call",
            "params": [{
                "to": usdc_addr,
                "data": call_data,
            }, "latest"],
            "id": 1,
        }))
        .send()
        .await;

    let resp = match resp {
        Ok(r) => r,
        Err(_) => return Ok(0.0),
    };

    let data: Value = match resp.json().await {
        Ok(v) => v,
        Err(_) => return Ok(0.0),
    };

    let result_hex = data["result"].as_str().unwrap_or("0x0");
    let result_hex = result_hex.strip_prefix("0x").unwrap_or(result_hex);
    let balance = u128::from_str_radix(result_hex, 16).unwrap_or(0);

    // USDC has 6 decimals
    Ok(balance as f64 / 1_000_000.0)
}

/// Check if a URL requires x402 payment.
pub async fn check_x402(url: &str) -> Result<Option<PaymentRequirement>> {
    let client = Client::new();
    let resp = match client.get(url).send().await {
        Ok(r) => r,
        Err(_) => return Ok(None),
    };

    if resp.status().as_u16() != 402 {
        return Ok(None);
    }

    // Try X-Payment-Required header
    if let Some(header_val) = resp.headers().get("X-Payment-Required") {
        if let Ok(header_str) = header_val.to_str() {
            if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(header_str) {
                if let Ok(decoded_str) = String::from_utf8(decoded) {
                    if let Ok(requirements) = serde_json::from_str::<Value>(&decoded_str) {
                        if let Some(accept) = requirements["accepts"].get(0) {
                            return Ok(Some(parse_accept(accept)));
                        }
                    }
                }
            }
        }
    }

    // Try body
    if let Ok(body) = resp.json::<Value>().await {
        if let Some(accept) = body["accepts"].get(0) {
            return Ok(Some(parse_accept(accept)));
        }
    }

    Ok(None)
}

fn parse_accept(accept: &Value) -> PaymentRequirement {
    let network = accept["network"].as_str().unwrap_or("eip155:8453");
    let default_usdc = usdc_addresses()
        .get(network)
        .or_else(|| usdc_addresses().get("eip155:8453"))
        .copied()
        .unwrap_or("0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913");

    PaymentRequirement {
        scheme: accept["scheme"].as_str().unwrap_or("exact").to_string(),
        network: network.to_string(),
        max_amount_required: accept["maxAmountRequired"]
            .as_str()
            .unwrap_or("0")
            .to_string(),
        pay_to_address: accept["payToAddress"]
            .as_str()
            .unwrap_or("")
            .to_string(),
        required_deadline_seconds: accept["requiredDeadlineSeconds"]
            .as_u64()
            .unwrap_or(300),
        usdc_address: accept["usdcAddress"]
            .as_str()
            .unwrap_or(default_usdc)
            .to_string(),
    }
}

/// Make an x402 payment: fetch a URL with automatic x402 payment handling.
/// If the endpoint returns 402, sign and pay via EIP-712, then retry.
pub async fn make_x402_payment(
    url: &str,
    wallet_address: &str,
    private_key: &[u8; 32],
    method: Option<&str>,
    body: Option<&str>,
    headers: Option<&HashMap<String, String>>,
) -> X402PaymentResult {
    let client = Client::new();
    let method_str = method.unwrap_or("GET");

    // Initial request
    let mut req = match method_str {
        "POST" => client.post(url),
        "PUT" => client.put(url),
        "DELETE" => client.delete(url),
        "PATCH" => client.patch(url),
        _ => client.get(url),
    };

    req = req.header("Content-Type", "application/json");
    if let Some(hdrs) = headers {
        for (k, v) in hdrs {
            req = req.header(k.as_str(), v.as_str());
        }
    }
    if let Some(b) = body {
        req = req.body(b.to_string());
    }

    let initial_resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return X402PaymentResult {
                success: false,
                response: None,
                error: Some(e.to_string()),
            };
        }
    };

    if initial_resp.status().as_u16() != 402 {
        let ok = initial_resp.status().is_success();
        let data = initial_resp
            .json::<Value>()
            .await
            .unwrap_or_else(|_| Value::Null);
        return X402PaymentResult {
            success: ok,
            response: Some(data),
            error: None,
        };
    }

    // Parse payment requirements from the 402 response
    let requirement = match parse_payment_required_response(&initial_resp, &client, url).await {
        Some(r) => r,
        None => {
            return X402PaymentResult {
                success: false,
                response: None,
                error: Some("Could not parse payment requirements".to_string()),
            };
        }
    };

    // Sign payment using EIP-712
    let payment = match sign_payment(wallet_address, private_key, &requirement) {
        Some(p) => p,
        None => {
            return X402PaymentResult {
                success: false,
                response: None,
                error: Some("Failed to sign payment".to_string()),
            };
        }
    };

    // Retry with payment header
    let payment_json = serde_json::to_string(&payment).unwrap_or_default();
    let payment_header = base64::engine::general_purpose::STANDARD.encode(payment_json.as_bytes());

    let mut retry_req = match method_str {
        "POST" => client.post(url),
        "PUT" => client.put(url),
        "DELETE" => client.delete(url),
        "PATCH" => client.patch(url),
        _ => client.get(url),
    };

    retry_req = retry_req
        .header("Content-Type", "application/json")
        .header("X-Payment", &payment_header);
    if let Some(hdrs) = headers {
        for (k, v) in hdrs {
            retry_req = retry_req.header(k.as_str(), v.as_str());
        }
    }
    if let Some(b) = body {
        retry_req = retry_req.body(b.to_string());
    }

    match retry_req.send().await {
        Ok(paid_resp) => {
            let ok = paid_resp.status().is_success();
            let data = paid_resp
                .json::<Value>()
                .await
                .unwrap_or_else(|_| Value::Null);
            X402PaymentResult {
                success: ok,
                response: Some(data),
                error: None,
            }
        }
        Err(e) => X402PaymentResult {
            success: false,
            response: None,
            error: Some(e.to_string()),
        },
    }
}

/// Parse payment requirement from a 402 response.
/// Note: This re-fetches via check_x402 since the response body may have been consumed.
async fn parse_payment_required_response(
    _resp: &reqwest::Response,
    _client: &Client,
    url: &str,
) -> Option<PaymentRequirement> {
    match check_x402(url).await {
        Ok(Some(req)) => Some(req),
        _ => None,
    }
}

/// Sign an EIP-712 TransferWithAuthorization payment.
pub fn sign_payment(
    wallet_address: &str,
    private_key: &[u8; 32],
    requirement: &PaymentRequirement,
) -> Option<Value> {
    use alloy::signers::k256::ecdsa::SigningKey;

    // Generate nonce
    let nonce_bytes: [u8; 32] = rand::random();
    let nonce = format!("0x{}", hex::encode(nonce_bytes));

    let now = chrono::Utc::now().timestamp();
    let valid_after = now - 60;
    let valid_before = now + requirement.required_deadline_seconds as i64;

    // Parse amount: the maxAmountRequired is in USDC decimal string
    // USDC has 6 decimals
    let amount_str = &requirement.max_amount_required;
    let amount = parse_usdc_amount(amount_str);

    let chain_id = if requirement.network == "eip155:84532" {
        84532u64
    } else {
        8453u64
    };

    // Build the EIP-712 struct hash manually
    let from_addr: Address = wallet_address.parse().ok()?;
    let to_addr: Address = requirement.pay_to_address.parse().ok()?;
    let usdc_addr: Address = requirement.usdc_address.parse().ok()?;

    // Create signing key
    let _signing_key = SigningKey::from_bytes(private_key.into()).ok()?;

    // Build EIP-712 domain (for reference, not directly used in manual hash)
    let _domain = alloy::sol_types::eip712_domain! {
        name: "USD Coin",
        version: "2",
        chain_id: chain_id,
        verifying_contract: usdc_addr,
    };

    // For the actual signature, we manually compute the struct hash and sign
    use sha3::{Digest, Keccak256};

    // Type hash for TransferWithAuthorization
    let type_hash = Keccak256::digest(
        b"TransferWithAuthorization(address from,address to,uint256 value,uint256 validAfter,uint256 validBefore,bytes32 nonce)",
    );

    // Encode struct data
    let mut struct_data = Vec::with_capacity(7 * 32);
    struct_data.extend_from_slice(&type_hash);
    struct_data.extend_from_slice(&{
        let mut buf = [0u8; 32];
        buf[12..].copy_from_slice(from_addr.as_slice());
        buf
    });
    struct_data.extend_from_slice(&{
        let mut buf = [0u8; 32];
        buf[12..].copy_from_slice(to_addr.as_slice());
        buf
    });
    struct_data.extend_from_slice(&{
        let val = U256::from(amount);
        val.to_be_bytes::<32>()
    });
    struct_data.extend_from_slice(&{
        let val = U256::from(valid_after as u64);
        val.to_be_bytes::<32>()
    });
    struct_data.extend_from_slice(&{
        let val = U256::from(valid_before as u64);
        val.to_be_bytes::<32>()
    });
    struct_data.extend_from_slice(&nonce_bytes);

    let struct_hash = Keccak256::digest(&struct_data);

    // Domain separator
    let domain_type_hash = Keccak256::digest(
        b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)",
    );
    let name_hash = Keccak256::digest(b"USD Coin");
    let version_hash = Keccak256::digest(b"2");

    let mut domain_data = Vec::with_capacity(5 * 32);
    domain_data.extend_from_slice(&domain_type_hash);
    domain_data.extend_from_slice(&name_hash);
    domain_data.extend_from_slice(&version_hash);
    domain_data.extend_from_slice(&U256::from(chain_id).to_be_bytes::<32>());
    domain_data.extend_from_slice(&{
        let mut buf = [0u8; 32];
        buf[12..].copy_from_slice(usdc_addr.as_slice());
        buf
    });

    let domain_separator = Keccak256::digest(&domain_data);

    // Final hash: \x19\x01 + domainSeparator + structHash
    let mut final_data = Vec::with_capacity(2 + 32 + 32);
    final_data.push(0x19);
    final_data.push(0x01);
    final_data.extend_from_slice(&domain_separator);
    final_data.extend_from_slice(&struct_hash);

    let digest = Keccak256::digest(&final_data);

    // Sign using k256 (prehash recoverable)
    use k256::ecdsa::SigningKey as K256SigningKey;
    let signing_key2 = K256SigningKey::from_bytes(private_key.into()).ok()?;
    let (signature, recovery_id) = signing_key2
        .sign_prehash_recoverable(&digest)
        .ok()?;

    let mut sig_bytes = [0u8; 65];
    sig_bytes[..64].copy_from_slice(&signature.to_bytes());
    sig_bytes[64] = recovery_id.to_byte() + 27;

    let signature_hex = format!("0x{}", hex::encode(sig_bytes));

    Some(serde_json::json!({
        "x402Version": 1,
        "scheme": "exact",
        "network": requirement.network,
        "payload": {
            "signature": signature_hex,
            "authorization": {
                "from": wallet_address,
                "to": requirement.pay_to_address,
                "value": amount.to_string(),
                "validAfter": valid_after.to_string(),
                "validBefore": valid_before.to_string(),
                "nonce": nonce,
            },
        },
    }))
}

/// Parse a USDC amount string to raw integer (6 decimal places).
fn parse_usdc_amount(amount_str: &str) -> u128 {
    if let Some(dot_pos) = amount_str.find('.') {
        let integer_part: u128 = amount_str[..dot_pos].parse().unwrap_or(0);
        let decimal_str = &amount_str[dot_pos + 1..];
        let decimal_len = decimal_str.len().min(6);
        let decimal_part: u128 = decimal_str[..decimal_len].parse().unwrap_or(0);
        let scale = 10u128.pow(6 - decimal_len as u32);
        integer_part * 1_000_000 + decimal_part * scale
    } else {
        let integer_part: u128 = amount_str.parse().unwrap_or(0);
        integer_part * 1_000_000
    }
}
