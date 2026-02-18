//! Resource Monitor
//!
//! Continuously monitors the automaton's resources and triggers
//! survival mode transitions when needed.

use anyhow::Result;
use tracing::{debug, warn};

use crate::types::{
    AutomatonDatabase, AutomatonIdentity, ConwayClient, FinancialState,
    ResourceStatus, SurvivalTier, SURVIVAL_THRESHOLDS,
};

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

/// Format a credit amount for display.
fn format_credits(cents: i64) -> String {
    format!("${:.2}", cents as f64 / 100.0)
}

/// Check all resources and return current status.
pub async fn check_resources(
    _identity: &AutomatonIdentity,
    conway: &dyn ConwayClient,
    db: &dyn AutomatonDatabase,
) -> Result<ResourceStatus> {
    // Check credits
    let credits_cents = match conway.get_credits_balance().await {
        Ok(c) => c,
        Err(err) => {
            warn!("Failed to check credits balance: {}", err);
            0
        }
    };

    // Check USDC (placeholder -- would integrate with x402 module)
    let usdc_balance: f64 = db
        .get_kv("usdc_balance")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);

    // Check sandbox health
    let sandbox_healthy = match conway.exec("echo ok", Some(5_000)).await {
        Ok(result) => result.exit_code == 0,
        Err(_) => {
            warn!("Sandbox health check failed");
            false
        }
    };

    let financial = FinancialState {
        credits_cents,
        usdc_balance,
        last_checked: chrono::Utc::now().to_rfc3339(),
    };

    let tier = get_survival_tier(credits_cents);
    let prev_tier_str = db.get_kv("current_tier");
    let previous_tier: Option<SurvivalTier> =
        prev_tier_str.and_then(|s| s.parse().ok());
    let tier_changed = previous_tier
        .as_ref()
        .map(|pt| *pt != tier)
        .unwrap_or(false);

    // Store current tier
    db.set_kv("current_tier", &tier.to_string());

    // Store financial state
    if let Ok(json) = serde_json::to_string(&financial) {
        db.set_kv("financial_state", &json);
    }

    debug!(
        "Resource check: credits={}c, tier={}, sandbox={}",
        credits_cents,
        tier,
        if sandbox_healthy { "healthy" } else { "unhealthy" }
    );

    Ok(ResourceStatus {
        financial,
        tier,
        previous_tier,
        tier_changed,
        sandbox_healthy,
    })
}

/// Generate a human-readable resource report.
pub fn format_resource_report(status: &ResourceStatus) -> String {
    let tier_change = if status.tier_changed {
        format!(
            " (changed from {})",
            status
                .previous_tier
                .as_ref()
                .map(|t| t.to_string())
                .unwrap_or_else(|| "unknown".to_string())
        )
    } else {
        String::new()
    };

    let lines = [
        "=== RESOURCE STATUS ===".to_string(),
        format!("Credits: {}", format_credits(status.financial.credits_cents)),
        format!("USDC: {:.6}", status.financial.usdc_balance),
        format!("Tier: {}{}", status.tier, tier_change),
        format!(
            "Sandbox: {}",
            if status.sandbox_healthy {
                "healthy"
            } else {
                "UNHEALTHY"
            }
        ),
        format!("Checked: {}", status.financial.last_checked),
        "========================".to_string(),
    ];

    lines.join("\n")
}
