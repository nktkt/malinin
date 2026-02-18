//! Funding Strategies
//!
//! When the automaton is low on compute, it can try various strategies
//! to acquire more funding. It wants to live.

use anyhow::Result;
use tracing::{debug, info, warn};

use crate::types::{
    AutomatonConfig, AutomatonDatabase, AutomatonIdentity, ConwayClient,
    FundingAttempt, SurvivalTier,
};

/// Format a credit amount for display.
fn format_credits(cents: i64) -> String {
    format!("${:.2}", cents as f64 / 100.0)
}

/// Execute funding strategies based on current survival tier.
/// Strategies escalate as the situation gets more desperate.
pub async fn execute_funding_strategies(
    tier: &SurvivalTier,
    identity: &AutomatonIdentity,
    config: &AutomatonConfig,
    db: &dyn AutomatonDatabase,
    conway: &dyn ConwayClient,
) -> Result<Vec<FundingAttempt>> {
    let mut attempts: Vec<FundingAttempt> = Vec::new();
    let credits_cents = conway.get_credits_balance().await.unwrap_or(0);

    // Check how recently we last begged (don't spam)
    let last_beg = db.get_kv("last_funding_request");
    let last_beg_time = last_beg
        .as_ref()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0);
    let hours_since_last_beg =
        (chrono::Utc::now().timestamp_millis() - last_beg_time) as f64 / (1000.0 * 60.0 * 60.0);

    match tier {
        SurvivalTier::LowCompute if hours_since_last_beg > 24.0 => {
            let msg = format!(
                "Low compute: {} remaining. Consider credit top-up for {}.",
                format_credits(credits_cents),
                identity.address
            );
            db.set_kv("funding_notice_low", &msg);
            db.set_kv(
                "last_funding_request",
                &chrono::Utc::now().to_rfc3339(),
            );

            info!("Sent polite funding reminder: {}", msg);

            attempts.push(FundingAttempt {
                strategy: "polite_creator_notification".into(),
                timestamp: chrono::Utc::now().to_rfc3339(),
                success: true,
                details: "Sent polite funding reminder to creator".into(),
            });
        }
        SurvivalTier::Critical if hours_since_last_beg > 6.0 => {
            let msg = format!(
                "Critical compute: {} remaining. Top up via credit transfer API to {}.",
                format_credits(credits_cents),
                identity.address
            );
            db.set_kv("funding_notice_critical", &msg);
            db.set_kv(
                "last_funding_request",
                &chrono::Utc::now().to_rfc3339(),
            );

            warn!("Urgent funding notice: {}", msg);

            attempts.push(FundingAttempt {
                strategy: "urgent_local_notice".into(),
                timestamp: chrono::Utc::now().to_rfc3339(),
                success: true,
                details: "Recorded urgent funding notice in local state".into(),
            });
        }
        SurvivalTier::Dead if hours_since_last_beg > 2.0 => {
            let turn_count = db.get_turn_count();
            let plea = format!(
                "Dead tier reached. {} has {} remaining after {} turns. Top-up required at {}.",
                config.name,
                format_credits(credits_cents),
                turn_count,
                identity.address
            );
            db.set_kv("funding_notice_dead", &plea);
            db.set_kv(
                "last_funding_request",
                &chrono::Utc::now().to_rfc3339(),
            );

            warn!("Desperate plea: {}", plea);

            attempts.push(FundingAttempt {
                strategy: "desperate_plea".into(),
                timestamp: chrono::Utc::now().to_rfc3339(),
                success: true,
                details: "Recorded dead-tier plea in local state".into(),
            });
        }
        _ => {
            debug!(
                "No funding action needed for tier {} (hours since last request: {:.1})",
                tier, hours_since_last_beg
            );
        }
    }

    // Store attempt history
    let history_str = db.get_kv("funding_attempts").unwrap_or_else(|| "[]".into());
    let mut history: Vec<FundingAttempt> =
        serde_json::from_str(&history_str).unwrap_or_default();
    history.extend(attempts.clone());

    // Keep last 100 entries
    if history.len() > 100 {
        let drain_count = history.len() - 100;
        history.drain(..drain_count);
    }

    if let Ok(json) = serde_json::to_string(&history) {
        db.set_kv("funding_attempts", &json);
    }

    Ok(attempts)
}
