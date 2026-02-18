//! Conway Credits Management
//!
//! Monitors the automaton's compute credit balance and triggers
//! survival mode transitions.

use anyhow::Result;
use chrono::Utc;

use crate::types::{
    AutomatonDatabase, ConwayClient, FinancialState, SurvivalTier, Transaction, TransactionType,
    SURVIVAL_THRESHOLDS,
};

/// Check the current financial state of the automaton.
pub async fn check_financial_state(
    conway: &dyn ConwayClient,
    usdc_balance: f64,
) -> Result<FinancialState> {
    let credits_cents = conway.get_credits_balance().await?;

    Ok(FinancialState {
        credits_cents,
        usdc_balance,
        last_checked: Utc::now().to_rfc3339(),
    })
}

/// Determine the survival tier based on current credits.
pub fn get_survival_tier(credits_cents: i64) -> SurvivalTier {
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
pub fn format_credits(cents: i64) -> String {
    format!("${:.2}", cents as f64 / 100.0)
}

/// Log a credit check to the database.
pub fn log_credit_check(db: &dyn AutomatonDatabase, state: &FinancialState) {
    let txn = Transaction {
        id: ulid::Ulid::new().to_string(),
        transaction_type: TransactionType::CreditCheck,
        amount_cents: Some(state.credits_cents),
        balance_after_cents: None,
        description: format!(
            "Balance check: {} credits, {:.4} USDC",
            format_credits(state.credits_cents),
            state.usdc_balance
        ),
        timestamp: state.last_checked.clone(),
    };
    db.insert_transaction(&txn);
}
