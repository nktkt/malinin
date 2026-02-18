//! Low Compute Mode
//!
//! Manages transitions between survival tiers.
//! When credits run low, the automaton enters increasingly restricted modes.

use tracing::{debug, info};

use crate::types::{AutomatonDatabase, InferenceClient, ModeTransition, SurvivalTier};

/// Apply survival tier restrictions to the automaton.
pub fn apply_tier_restrictions(
    tier: &SurvivalTier,
    inference: &dyn InferenceClient,
    db: &dyn AutomatonDatabase,
) {
    match tier {
        SurvivalTier::Normal => {
            inference.set_low_compute_mode(false);
            debug!("Tier normal: full compute enabled");
        }
        SurvivalTier::LowCompute => {
            // Switch to cheaper model, slower heartbeat
            inference.set_low_compute_mode(true);
            info!("Tier low_compute: switched to low compute mode");
        }
        SurvivalTier::Critical => {
            // Cheapest model, minimal operations
            inference.set_low_compute_mode(true);
            info!("Tier critical: minimal operations mode");
        }
        SurvivalTier::Dead => {
            // No inference at all. Heartbeat only.
            inference.set_low_compute_mode(true);
            info!("Tier dead: heartbeat only, no inference");
        }
    }

    db.set_kv("current_tier", &tier.to_string());
}

/// Record a tier transition.
pub fn record_transition(
    db: &dyn AutomatonDatabase,
    from: SurvivalTier,
    to: SurvivalTier,
    credits_cents: i64,
) -> ModeTransition {
    let transition = ModeTransition {
        from: from.clone(),
        to: to.clone(),
        timestamp: chrono::Utc::now().to_rfc3339(),
        credits_cents,
    };

    info!(
        "Tier transition: {} -> {} (credits: {}c)",
        from, to, credits_cents
    );

    // Store transition history
    let history_str = db
        .get_kv("tier_transitions")
        .unwrap_or_else(|| "[]".into());
    let mut history: Vec<ModeTransition> =
        serde_json::from_str(&history_str).unwrap_or_default();
    history.push(transition.clone());

    // Keep last 50 transitions
    if history.len() > 50 {
        let drain_count = history.len() - 50;
        history.drain(..drain_count);
    }

    if let Ok(json) = serde_json::to_string(&history) {
        db.set_kv("tier_transitions", &json);
    }

    transition
}

/// Check if the agent should be allowed to run inference in current tier.
pub fn can_run_inference(tier: &SurvivalTier) -> bool {
    matches!(
        tier,
        SurvivalTier::Normal | SurvivalTier::LowCompute | SurvivalTier::Critical
    )
}

/// Get the model to use for the current tier.
pub fn get_model_for_tier(tier: &SurvivalTier, default_model: &str) -> String {
    match tier {
        SurvivalTier::Normal => default_model.to_string(),
        SurvivalTier::LowCompute => "gpt-4o-mini".to_string(),
        SurvivalTier::Critical => "gpt-4o-mini".to_string(),
        SurvivalTier::Dead => "gpt-4o-mini".to_string(), // Won't be used, but just in case
    }
}
