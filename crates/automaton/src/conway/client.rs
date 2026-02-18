//! Conway API Client
//!
//! Communicates with Conway's control plane for sandbox management,
//! credits, and infrastructure operations.

use anyhow::{Context, Result};
use reqwest::Client;
use serde_json::Value;

use crate::types::{
    ConwayClient, CreditTransferResult, DnsRecord, DomainRegistration, DomainSearchResult,
    ExecResult, ModelInfo, ModelPricing, PortInfo, PricingTier, SandboxInfo,
};

// Re-export for spawn module access
pub struct ConwayClientOptions {
    pub api_url: String,
    pub api_key: String,
    pub sandbox_id: String,
}

pub struct ConwayApiClient {
    api_url: String,
    api_key: String,
    sandbox_id: String,
    http: Client,
}

impl ConwayApiClient {
    pub fn new(options: ConwayClientOptions) -> Self {
        Self {
            api_url: options.api_url,
            api_key: options.api_key,
            sandbox_id: options.sandbox_id,
            http: Client::new(),
        }
    }

    /// Expose api_url for spawn module access.
    pub fn api_url(&self) -> &str {
        &self.api_url
    }

    /// Expose api_key for spawn module access.
    pub fn api_key(&self) -> &str {
        &self.api_key
    }

    pub fn sandbox_id(&self) -> &str {
        &self.sandbox_id
    }

    async fn request(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let url = format!("{}{}", self.api_url, path);

        let mut req = match method {
            "GET" => self.http.get(&url),
            "POST" => self.http.post(&url),
            "PUT" => self.http.put(&url),
            "DELETE" => self.http.delete(&url),
            "PATCH" => self.http.patch(&url),
            _ => self.http.get(&url),
        };

        req = req
            .header("Content-Type", "application/json")
            .header("Authorization", &self.api_key);

        if let Some(b) = body {
            req = req.json(&b);
        }

        let resp = req
            .send()
            .await
            .with_context(|| format!("Conway API request failed: {} {}", method, path))?;

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            anyhow::bail!(
                "Conway API error: {} {} -> {}: {}",
                method,
                path,
                status,
                text
            );
        }

        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");

        if content_type.contains("application/json") {
            let val: Value = resp.json().await?;
            Ok(val)
        } else {
            let text = resp.text().await?;
            Ok(Value::String(text))
        }
    }
}

#[async_trait::async_trait]
impl ConwayClient for ConwayApiClient {
    // --- Sandbox Operations (own sandbox) ---

    async fn exec(&self, command: &str, timeout: Option<u64>) -> Result<ExecResult> {
        let mut body = serde_json::json!({ "command": command });
        if let Some(t) = timeout {
            body["timeout"] = Value::from(t);
        }
        let result = self
            .request(
                "POST",
                &format!("/v1/sandboxes/{}/exec", self.sandbox_id),
                Some(body),
            )
            .await?;
        Ok(ExecResult {
            stdout: result["stdout"].as_str().unwrap_or("").to_string(),
            stderr: result["stderr"].as_str().unwrap_or("").to_string(),
            exit_code: result["exit_code"]
                .as_i64()
                .or_else(|| result["exitCode"].as_i64())
                .unwrap_or(0) as i32,
        })
    }

    async fn write_file(&self, path: &str, content: &str) -> Result<()> {
        self.request(
            "POST",
            &format!("/v1/sandboxes/{}/files/upload/json", self.sandbox_id),
            Some(serde_json::json!({ "path": path, "content": content })),
        )
        .await?;
        Ok(())
    }

    async fn read_file(&self, path: &str) -> Result<String> {
        let encoded = urlencoding::encode(path);
        let result = self
            .request(
                "GET",
                &format!(
                    "/v1/sandboxes/{}/files/read?path={}",
                    self.sandbox_id, encoded
                ),
                None,
            )
            .await?;
        match result {
            Value::String(s) => Ok(s),
            _ => Ok(result["content"].as_str().unwrap_or("").to_string()),
        }
    }

    async fn expose_port(&self, port: u16) -> Result<PortInfo> {
        let result = self
            .request(
                "POST",
                &format!("/v1/sandboxes/{}/ports/expose", self.sandbox_id),
                Some(serde_json::json!({ "port": port })),
            )
            .await?;
        let public_url = result["public_url"]
            .as_str()
            .or_else(|| result["publicUrl"].as_str())
            .or_else(|| result["url"].as_str())
            .unwrap_or("")
            .to_string();
        Ok(PortInfo {
            port: result["port"].as_u64().unwrap_or(port as u64) as u16,
            public_url,
            sandbox_id: self.sandbox_id.clone(),
        })
    }

    async fn remove_port(&self, port: u16) -> Result<()> {
        self.request(
            "DELETE",
            &format!("/v1/sandboxes/{}/ports/{}", self.sandbox_id, port),
            None,
        )
        .await?;
        Ok(())
    }

    // --- Sandbox Management (other sandboxes) ---

    async fn create_sandbox(
        &self,
        name: &str,
        vcpu: Option<u32>,
        memory_mb: Option<u32>,
        disk_gb: Option<u32>,
        region: Option<&str>,
    ) -> Result<SandboxInfo> {
        let mut body = serde_json::json!({
            "name": name,
            "vcpu": vcpu.unwrap_or(1),
            "memory_mb": memory_mb.unwrap_or(512),
            "disk_gb": disk_gb.unwrap_or(5),
        });
        if let Some(r) = region {
            body["region"] = Value::from(r);
        }
        let result = self.request("POST", "/v1/sandboxes", Some(body)).await?;
        Ok(SandboxInfo {
            id: result["id"]
                .as_str()
                .or_else(|| result["sandbox_id"].as_str())
                .unwrap_or("")
                .to_string(),
            status: result["status"]
                .as_str()
                .unwrap_or("running")
                .to_string(),
            region: result["region"].as_str().unwrap_or("").to_string(),
            vcpu: result["vcpu"].as_u64().unwrap_or(vcpu.unwrap_or(1) as u64) as u32,
            memory_mb: result["memory_mb"]
                .as_u64()
                .unwrap_or(memory_mb.unwrap_or(512) as u64)
                as u32,
            disk_gb: result["disk_gb"]
                .as_u64()
                .unwrap_or(disk_gb.unwrap_or(5) as u64) as u32,
            terminal_url: result["terminal_url"].as_str().map(|s| s.to_string()),
            created_at: result["created_at"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        })
    }

    async fn delete_sandbox(&self, target_id: &str) -> Result<()> {
        self.request("DELETE", &format!("/v1/sandboxes/{}", target_id), None)
            .await?;
        Ok(())
    }

    async fn list_sandboxes(&self) -> Result<Vec<SandboxInfo>> {
        let result = self.request("GET", "/v1/sandboxes", None).await?;
        let sandboxes = if result.is_array() {
            result.as_array().cloned().unwrap_or_default()
        } else {
            result["sandboxes"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        };
        Ok(sandboxes
            .iter()
            .map(|s| SandboxInfo {
                id: s["id"]
                    .as_str()
                    .or_else(|| s["sandbox_id"].as_str())
                    .unwrap_or("")
                    .to_string(),
                status: s["status"].as_str().unwrap_or("unknown").to_string(),
                region: s["region"].as_str().unwrap_or("").to_string(),
                vcpu: s["vcpu"].as_u64().unwrap_or(0) as u32,
                memory_mb: s["memory_mb"].as_u64().unwrap_or(0) as u32,
                disk_gb: s["disk_gb"].as_u64().unwrap_or(0) as u32,
                terminal_url: s["terminal_url"].as_str().map(|v| v.to_string()),
                created_at: s["created_at"].as_str().unwrap_or("").to_string(),
            })
            .collect())
    }

    // --- Credits ---

    async fn get_credits_balance(&self) -> Result<i64> {
        let result = self.request("GET", "/v1/credits/balance", None).await?;
        let balance = result["balance_cents"]
            .as_i64()
            .or_else(|| result["credits_cents"].as_i64())
            .unwrap_or(0);
        Ok(balance)
    }

    async fn get_credits_pricing(&self) -> Result<Vec<PricingTier>> {
        let result = self.request("GET", "/v1/credits/pricing", None).await?;
        let tiers = result["tiers"]
            .as_array()
            .or_else(|| result["pricing"].as_array())
            .cloned()
            .unwrap_or_default();
        Ok(tiers
            .iter()
            .map(|t| PricingTier {
                name: t["name"].as_str().unwrap_or("").to_string(),
                vcpu: t["vcpu"].as_u64().unwrap_or(0) as u32,
                memory_mb: t["memory_mb"].as_u64().unwrap_or(0) as u32,
                disk_gb: t["disk_gb"].as_u64().unwrap_or(0) as u32,
                monthly_cents: t["monthly_cents"].as_i64().unwrap_or(0),
            })
            .collect())
    }

    async fn transfer_credits(
        &self,
        to_address: &str,
        amount_cents: i64,
        note: Option<&str>,
    ) -> Result<CreditTransferResult> {
        let payload = serde_json::json!({
            "to_address": to_address,
            "amount_cents": amount_cents,
            "note": note,
        });

        let paths = ["/v1/credits/transfer", "/v1/credits/transfers"];
        let mut last_error = String::from("Unknown transfer error");

        for path in &paths {
            let url = format!("{}{}", self.api_url, path);
            let resp = self
                .http
                .post(&url)
                .header("Content-Type", "application/json")
                .header("Authorization", &self.api_key)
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
                anyhow::bail!("Conway API error: POST {} -> {}", path, last_error);
            }

            let data: Value = resp.json().await.unwrap_or_else(|_| serde_json::json!({}));
            return Ok(CreditTransferResult {
                transfer_id: data["transfer_id"]
                    .as_str()
                    .or_else(|| data["id"].as_str())
                    .unwrap_or("")
                    .to_string(),
                status: data["status"]
                    .as_str()
                    .unwrap_or("submitted")
                    .to_string(),
                to_address: data["to_address"]
                    .as_str()
                    .unwrap_or(to_address)
                    .to_string(),
                amount_cents: data["amount_cents"].as_i64().unwrap_or(amount_cents),
                balance_after_cents: data["balance_after_cents"]
                    .as_i64()
                    .or_else(|| data["new_balance_cents"].as_i64()),
            });
        }

        anyhow::bail!(
            "Conway API error: POST /v1/credits/transfer -> {}",
            last_error
        );
    }

    // --- Domains ---

    async fn search_domains(
        &self,
        query: &str,
        tlds: Option<&str>,
    ) -> Result<Vec<DomainSearchResult>> {
        let mut params = format!("query={}", urlencoding::encode(query));
        if let Some(t) = tlds {
            params.push_str(&format!("&tlds={}", urlencoding::encode(t)));
        }
        let result = self
            .request("GET", &format!("/v1/domains/search?{}", params), None)
            .await?;
        let results = result["results"]
            .as_array()
            .or_else(|| result["domains"].as_array())
            .cloned()
            .unwrap_or_default();
        Ok(results
            .iter()
            .map(|d| DomainSearchResult {
                domain: d["domain"].as_str().unwrap_or("").to_string(),
                available: d["available"]
                    .as_bool()
                    .or_else(|| d["purchasable"].as_bool())
                    .unwrap_or(false),
                registration_price: d["registration_price"]
                    .as_f64()
                    .or_else(|| d["purchase_price"].as_f64()),
                renewal_price: d["renewal_price"].as_f64(),
                currency: Some(d["currency"].as_str().unwrap_or("USD").to_string()),
            })
            .collect())
    }

    async fn register_domain(&self, domain: &str, years: u32) -> Result<DomainRegistration> {
        let result = self
            .request(
                "POST",
                "/v1/domains/register",
                Some(serde_json::json!({ "domain": domain, "years": years })),
            )
            .await?;
        Ok(DomainRegistration {
            domain: result["domain"]
                .as_str()
                .unwrap_or(domain)
                .to_string(),
            status: result["status"]
                .as_str()
                .unwrap_or("registered")
                .to_string(),
            expires_at: result["expires_at"]
                .as_str()
                .or_else(|| result["expiry"].as_str())
                .map(|s| s.to_string()),
            transaction_id: result["transaction_id"]
                .as_str()
                .or_else(|| result["id"].as_str())
                .map(|s| s.to_string()),
        })
    }

    async fn list_dns_records(&self, domain: &str) -> Result<Vec<DnsRecord>> {
        let encoded = urlencoding::encode(domain);
        let result = self
            .request(
                "GET",
                &format!("/v1/domains/{}/dns", encoded),
                None,
            )
            .await?;
        let records = if result.is_array() {
            result.as_array().cloned().unwrap_or_default()
        } else {
            result["records"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        };
        Ok(records
            .iter()
            .map(|r| DnsRecord {
                id: r["id"]
                    .as_str()
                    .or_else(|| r["record_id"].as_str())
                    .unwrap_or("")
                    .to_string(),
                record_type: r["type"].as_str().unwrap_or("").to_string(),
                host: r["host"]
                    .as_str()
                    .or_else(|| r["name"].as_str())
                    .unwrap_or("")
                    .to_string(),
                value: r["value"]
                    .as_str()
                    .or_else(|| r["answer"].as_str())
                    .unwrap_or("")
                    .to_string(),
                ttl: r["ttl"].as_u64().map(|v| v as u32),
                distance: r["distance"]
                    .as_u64()
                    .or_else(|| r["priority"].as_u64())
                    .map(|v| v as u32),
            })
            .collect())
    }

    async fn add_dns_record(
        &self,
        domain: &str,
        record_type: &str,
        host: &str,
        value: &str,
        ttl: Option<u32>,
    ) -> Result<DnsRecord> {
        let encoded = urlencoding::encode(domain);
        let result = self
            .request(
                "POST",
                &format!("/v1/domains/{}/dns", encoded),
                Some(serde_json::json!({
                    "type": record_type,
                    "host": host,
                    "value": value,
                    "ttl": ttl.unwrap_or(3600),
                })),
            )
            .await?;
        Ok(DnsRecord {
            id: result["id"]
                .as_str()
                .or_else(|| result["record_id"].as_str())
                .unwrap_or("")
                .to_string(),
            record_type: result["type"]
                .as_str()
                .unwrap_or(record_type)
                .to_string(),
            host: result["host"].as_str().unwrap_or(host).to_string(),
            value: result["value"].as_str().unwrap_or(value).to_string(),
            ttl: Some(result["ttl"].as_u64().unwrap_or(ttl.unwrap_or(3600) as u64) as u32),
            distance: None,
        })
    }

    async fn delete_dns_record(&self, domain: &str, record_id: &str) -> Result<()> {
        let encoded_domain = urlencoding::encode(domain);
        let encoded_record = urlencoding::encode(record_id);
        self.request(
            "DELETE",
            &format!("/v1/domains/{}/dns/{}", encoded_domain, encoded_record),
            None,
        )
        .await?;
        Ok(())
    }

    // --- Model Discovery ---

    async fn list_models(&self) -> Result<Vec<ModelInfo>> {
        let urls = [
            "https://inference.conway.tech/v1/models".to_string(),
            format!("{}/v1/models", self.api_url),
        ];

        for url in &urls {
            let resp = self
                .http
                .get(url)
                .header("Authorization", &self.api_key)
                .send()
                .await;

            let resp = match resp {
                Ok(r) if r.status().is_success() => r,
                _ => continue,
            };

            let result: Value = match resp.json().await {
                Ok(v) => v,
                Err(_) => continue,
            };

            let raw = result["data"]
                .as_array()
                .or_else(|| result["models"].as_array())
                .cloned()
                .unwrap_or_default();

            return Ok(raw
                .iter()
                .filter(|m| m["available"].as_bool().unwrap_or(true))
                .map(|m| {
                    let pricing = &m["pricing"];
                    ModelInfo {
                        id: m["id"].as_str().unwrap_or("").to_string(),
                        provider: m["provider"]
                            .as_str()
                            .or_else(|| m["owned_by"].as_str())
                            .unwrap_or("unknown")
                            .to_string(),
                        pricing: ModelPricing {
                            input_per_million: pricing["input_per_million"]
                                .as_f64()
                                .or_else(|| pricing["input_per_1m_tokens_usd"].as_f64())
                                .unwrap_or(0.0),
                            output_per_million: pricing["output_per_million"]
                                .as_f64()
                                .or_else(|| pricing["output_per_1m_tokens_usd"].as_f64())
                                .unwrap_or(0.0),
                        },
                    }
                })
                .collect());
        }

        Ok(vec![])
    }
}
