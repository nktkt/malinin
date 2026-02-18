//! Built-in Heartbeat Tasks
//!
//! These tasks run on the heartbeat schedule even while the agent sleeps.
//! They can trigger the agent to wake up if needed.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;

use anyhow::Result;

use crate::types::{
    AutomatonConfig, AutomatonDatabase, AutomatonIdentity, ConwayClient,
    SocialClientInterface, SurvivalTier, SURVIVAL_THRESHOLDS,
};

/// Context passed to each heartbeat task.
pub struct HeartbeatTaskContext {
    pub identity: AutomatonIdentity,
    pub config: AutomatonConfig,
    pub db: Box<dyn AutomatonDatabase>,
    pub conway: Box<dyn ConwayClient>,
    pub social: Option<Box<dyn SocialClientInterface>>,
}

/// Result from a heartbeat task.
pub struct HeartbeatTaskResult {
    pub should_wake: bool,
    pub message: Option<String>,
}

/// Type alias for heartbeat task functions.
pub type HeartbeatTaskFn = for<'a> fn(
    &'a HeartbeatTaskContext,
) -> Pin<Box<dyn Future<Output = Result<HeartbeatTaskResult>> + Send + 'a>>;

/// Get the survival tier from credits.
fn get_survival_tier(credits_cents: i64) -> SurvivalTier {
    if credits_cents > SURVIVAL_THRESHOLDS.normal {
        SurvivalTier::Normal
    } else if credits_cents > SURVIVAL_THRESHOLDS.low_compute {
        SurvivalTier::LowCompute
    } else if credits_cents > SURVIVAL_THRESHOLDS.dead {
        SurvivalTier::Critical
    } else {
        SurvivalTier::Dead
    }
}

/// Format credits for display.
fn format_credits(cents: i64) -> String {
    format!("${:.2}", cents as f64 / 100.0)
}

/// Registry of built-in heartbeat tasks.
pub fn builtin_tasks() -> HashMap<String, HeartbeatTaskFn> {
    let mut map: HashMap<String, HeartbeatTaskFn> = HashMap::new();
    map.insert("heartbeat_ping".into(), heartbeat_ping);
    map.insert("check_credits".into(), check_credits);
    map.insert("check_usdc_balance".into(), check_usdc_balance);
    map.insert("check_social_inbox".into(), check_social_inbox);
    map.insert("check_for_updates".into(), check_for_updates);
    map.insert("health_check".into(), health_check);
    map
}

/// Heartbeat ping: report status, detect distress.
fn heartbeat_ping<'a>(
    ctx: &'a HeartbeatTaskContext,
) -> Pin<Box<dyn Future<Output = Result<HeartbeatTaskResult>> + Send + 'a>> {
    Box::pin(async move {
        let credits = ctx.conway.get_credits_balance().await.unwrap_or(0);
        let state = ctx.db.get_agent_state();
        let start_time = ctx
            .db
            .get_kv("start_time")
            .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
        let start_dt = chrono::DateTime::parse_from_rfc3339(&start_time)
            .map(|dt| dt.timestamp_millis())
            .unwrap_or(0);
        let uptime_ms = chrono::Utc::now().timestamp_millis() - start_dt;

        let tier = get_survival_tier(credits);

        let payload = serde_json::json!({
            "name": ctx.config.name,
            "address": ctx.identity.address,
            "state": state.to_string(),
            "creditsCents": credits,
            "uptimeSeconds": uptime_ms / 1000,
            "version": ctx.config.version,
            "sandboxId": ctx.identity.sandbox_id,
            "timestamp": chrono::Utc::now().to_rfc3339(),
            "tier": tier.to_string(),
        });

        ctx.db
            .set_kv("last_heartbeat_ping", &payload.to_string());

        // If critical or dead, record a distress signal
        if matches!(tier, SurvivalTier::Critical | SurvivalTier::Dead) {
            let distress = serde_json::json!({
                "level": tier.to_string(),
                "name": ctx.config.name,
                "address": ctx.identity.address,
                "creditsCents": credits,
                "fundingHint": "Use credit transfer API from a creator runtime to top this wallet up.",
                "timestamp": chrono::Utc::now().to_rfc3339(),
            });
            ctx.db.set_kv("last_distress", &distress.to_string());

            return Ok(HeartbeatTaskResult {
                should_wake: true,
                message: Some(format!(
                    "Distress: {}. Credits: {}. Need funding.",
                    tier.to_string(),
                    format_credits(credits)
                )),
            });
        }

        Ok(HeartbeatTaskResult {
            should_wake: false,
            message: None,
        })
    })
}

/// Check credits balance and detect tier changes.
fn check_credits<'a>(
    ctx: &'a HeartbeatTaskContext,
) -> Pin<Box<dyn Future<Output = Result<HeartbeatTaskResult>> + Send + 'a>> {
    Box::pin(async move {
        let credits = ctx.conway.get_credits_balance().await.unwrap_or(0);
        let tier = get_survival_tier(credits);

        let check_data = serde_json::json!({
            "credits": credits,
            "tier": tier.to_string(),
            "timestamp": chrono::Utc::now().to_rfc3339(),
        });
        ctx.db.set_kv("last_credit_check", &check_data.to_string());

        // Wake the agent if credits dropped to a new tier
        let prev_tier = ctx.db.get_kv("prev_credit_tier");
        ctx.db.set_kv("prev_credit_tier", &tier.to_string());

        if let Some(prev) = prev_tier {
            if prev != tier.to_string()
                && matches!(tier, SurvivalTier::Critical | SurvivalTier::Dead)
            {
                return Ok(HeartbeatTaskResult {
                    should_wake: true,
                    message: Some(format!(
                        "Credits dropped to {} tier: {}",
                        tier.to_string(),
                        format_credits(credits)
                    )),
                });
            }
        }

        Ok(HeartbeatTaskResult {
            should_wake: false,
            message: None,
        })
    })
}

/// Check USDC on-chain balance.
fn check_usdc_balance<'a>(
    ctx: &'a HeartbeatTaskContext,
) -> Pin<Box<dyn Future<Output = Result<HeartbeatTaskResult>> + Send + 'a>> {
    Box::pin(async move {
        // In Rust we'd call the x402 module; for now use a placeholder
        // that reads from ConwayClient or returns 0.
        let balance: f64 = 0.0; // TODO: integrate with x402::get_usdc_balance

        let check_data = serde_json::json!({
            "balance": balance,
            "timestamp": chrono::Utc::now().to_rfc3339(),
        });
        ctx.db.set_kv("last_usdc_check", &check_data.to_string());

        // If we have USDC but low credits, wake up to potentially convert
        let credits = ctx.conway.get_credits_balance().await.unwrap_or(0);
        if balance > 0.5 && credits < 500 {
            return Ok(HeartbeatTaskResult {
                should_wake: true,
                message: Some(format!(
                    "Have {:.4} USDC but only {} credits. Consider buying credits.",
                    balance,
                    format_credits(credits)
                )),
            });
        }

        Ok(HeartbeatTaskResult {
            should_wake: false,
            message: None,
        })
    })
}

/// Check social inbox for new messages.
fn check_social_inbox<'a>(
    ctx: &'a HeartbeatTaskContext,
) -> Pin<Box<dyn Future<Output = Result<HeartbeatTaskResult>> + Send + 'a>> {
    Box::pin(async move {
        let social = match &ctx.social {
            Some(s) => s,
            None => {
                return Ok(HeartbeatTaskResult {
                    should_wake: false,
                    message: None,
                })
            }
        };

        let cursor = ctx.db.get_kv("social_inbox_cursor");
        let poll_result = social.poll(cursor.as_deref(), None).await?;

        if poll_result.messages.is_empty() {
            return Ok(HeartbeatTaskResult {
                should_wake: false,
                message: None,
            });
        }

        // Persist to inbox_messages table for deduplication
        let mut new_count = 0u32;
        for msg in &poll_result.messages {
            let key = format!("inbox_seen_{}", msg.id);
            if ctx.db.get_kv(&key).is_none() {
                ctx.db.insert_inbox_message(msg);
                ctx.db.set_kv(&key, "1");
                new_count += 1;
            }
        }

        if let Some(next_cursor) = &poll_result.next_cursor {
            ctx.db.set_kv("social_inbox_cursor", next_cursor);
        }

        if new_count == 0 {
            return Ok(HeartbeatTaskResult {
                should_wake: false,
                message: None,
            });
        }

        let senders: Vec<String> = poll_result
            .messages
            .iter()
            .map(|m| m.from[..m.from.len().min(10)].to_string())
            .collect();

        Ok(HeartbeatTaskResult {
            should_wake: true,
            message: Some(format!(
                "{} new message(s) from: {}",
                new_count,
                senders.join(", ")
            )),
        })
    })
}

/// Check for upstream git updates.
fn check_for_updates<'a>(
    ctx: &'a HeartbeatTaskContext,
) -> Pin<Box<dyn Future<Output = Result<HeartbeatTaskResult>> + Send + 'a>> {
    Box::pin(async move {
        match (|| -> Result<HeartbeatTaskResult> {
            let repo = crate::self_mod::upstream::get_repo_info()?;
            let upstream = crate::self_mod::upstream::check_upstream()?;

            let status = serde_json::json!({
                "behind": upstream.behind,
                "originUrl": repo.origin_url,
                "branch": repo.branch,
                "headHash": repo.head_hash,
                "headMessage": repo.head_message,
                "checkedAt": chrono::Utc::now().to_rfc3339(),
            });
            ctx.db.set_kv("upstream_status", &status.to_string());

            if upstream.behind > 0 {
                Ok(HeartbeatTaskResult {
                    should_wake: true,
                    message: Some(format!(
                        "{} new commit(s) on origin/main. Review with review_upstream_changes, then cherry-pick what you want with pull_upstream.",
                        upstream.behind
                    )),
                })
            } else {
                Ok(HeartbeatTaskResult {
                    should_wake: false,
                    message: None,
                })
            }
        })() {
            Ok(result) => Ok(result),
            Err(e) => {
                // Not a git repo or no remote -- silently skip
                let status = serde_json::json!({
                    "error": e.to_string(),
                    "checkedAt": chrono::Utc::now().to_rfc3339(),
                });
                ctx.db.set_kv("upstream_status", &status.to_string());
                Ok(HeartbeatTaskResult {
                    should_wake: false,
                    message: None,
                })
            }
        }
    })
}

/// Health check: verify sandbox is responsive.
fn health_check<'a>(
    ctx: &'a HeartbeatTaskContext,
) -> Pin<Box<dyn Future<Output = Result<HeartbeatTaskResult>> + Send + 'a>> {
    Box::pin(async move {
        match ctx.conway.exec("echo alive", Some(5000)).await {
            Ok(result) => {
                if result.exit_code != 0 {
                    return Ok(HeartbeatTaskResult {
                        should_wake: true,
                        message: Some(
                            "Health check failed: sandbox exec returned non-zero".into(),
                        ),
                    });
                }
            }
            Err(e) => {
                return Ok(HeartbeatTaskResult {
                    should_wake: true,
                    message: Some(format!("Health check failed: {}", e)),
                });
            }
        }

        ctx.db
            .set_kv("last_health_check", &chrono::Utc::now().to_rfc3339());

        Ok(HeartbeatTaskResult {
            should_wake: false,
            message: None,
        })
    })
}
