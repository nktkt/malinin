//! Heartbeat Daemon
//!
//! Runs periodic tasks on cron schedules inside the same process.
//! The heartbeat runs even when the agent is sleeping.
//! It IS the automaton's pulse. When it stops, the automaton is dead.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use chrono::Utc;
use cron::Schedule;
use tracing::{error, info};

use crate::types::{
    AutomatonConfig, AutomatonDatabase, AutomatonIdentity, ConwayClient,
    HeartbeatEntry, LogLevel, SocialClientInterface, SurvivalTier, SURVIVAL_THRESHOLDS,
};

use super::tasks::{builtin_tasks, HeartbeatTaskContext};

/// Options for creating the heartbeat daemon.
pub struct HeartbeatDaemonOptions {
    pub identity: AutomatonIdentity,
    pub config: AutomatonConfig,
    pub db: Box<dyn AutomatonDatabase>,
    pub conway: Box<dyn ConwayClient>,
    pub social: Option<Box<dyn SocialClientInterface>>,
    pub on_wake_request: Option<Box<dyn Fn(String) + Send + Sync>>,
}

/// The heartbeat daemon handle.
pub struct HeartbeatDaemon {
    running: Arc<AtomicBool>,
    cancel: tokio::sync::watch::Sender<bool>,
    handle: Option<tokio::task::JoinHandle<()>>,
    /// Shared context for force_run
    ctx: Arc<HeartbeatTaskContext>,
}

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

/// Check if a heartbeat entry is due to run based on its cron schedule.
fn is_due(entry: &HeartbeatEntry) -> bool {
    if !entry.enabled {
        return false;
    }
    if entry.schedule.is_empty() {
        return false;
    }

    let schedule = match entry.schedule.parse::<Schedule>() {
        Ok(s) => s,
        Err(_) => return false,
    };

    let base_time = if let Some(ref last_run) = entry.last_run {
        chrono::DateTime::parse_from_rfc3339(last_run)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now() - chrono::Duration::hours(24))
    } else {
        // Never run before -- assume it's due
        Utc::now() - chrono::Duration::hours(24)
    };

    match schedule.after(&base_time).next() {
        Some(next_run) => next_run <= Utc::now(),
        None => false,
    }
}

impl HeartbeatDaemon {
    /// Create and return the heartbeat daemon (does not start it yet).
    pub fn new(options: HeartbeatDaemonOptions) -> Self {
        let running = Arc::new(AtomicBool::new(false));
        let (cancel_tx, _) = tokio::sync::watch::channel(false);

        let ctx = Arc::new(HeartbeatTaskContext {
            identity: options.identity,
            config: options.config,
            db: options.db,
            conway: options.conway,
            social: options.social,
        });

        HeartbeatDaemon {
            running,
            cancel: cancel_tx,
            handle: None,
            ctx,
        }
    }

    /// Start the heartbeat daemon.
    pub fn start(&mut self) {
        if self.running.load(Ordering::SeqCst) {
            return;
        }
        self.running.store(true, Ordering::SeqCst);

        let tick_ms = if self.ctx.config.log_level == LogLevel::Debug {
            15_000u64
        } else {
            60_000u64
        };

        let running = self.running.clone();
        let ctx = self.ctx.clone();
        let mut cancel_rx = self.cancel.subscribe();

        info!(
            "[HEARTBEAT] Daemon started. Tick interval: {}s",
            tick_ms / 1000
        );

        let handle = tokio::spawn(async move {
            let mut interval =
                tokio::time::interval(tokio::time::Duration::from_millis(tick_ms));

            loop {
                tokio::select! {
                    _ = interval.tick() => {
                        if !running.load(Ordering::SeqCst) {
                            break;
                        }
                        tick(&ctx, None).await;
                    }
                    _ = cancel_rx.changed() => {
                        break;
                    }
                }
            }
        });

        self.handle = Some(handle);
    }

    /// Stop the heartbeat daemon.
    pub fn stop(&mut self) {
        if !self.running.load(Ordering::SeqCst) {
            return;
        }
        self.running.store(false, Ordering::SeqCst);
        let _ = self.cancel.send(true);

        info!("[HEARTBEAT] Daemon stopped.");
    }

    /// Check if the daemon is running.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Force-run a specific task by name.
    pub async fn force_run(&self, task_name: &str) -> Result<()> {
        let entries = self.ctx.db.get_heartbeat_entries();
        let entry = entries.iter().find(|e| e.name == task_name);

        if let Some(entry) = entry {
            execute_task(&self.ctx, entry, None).await;
        }

        Ok(())
    }
}

/// Execute a single heartbeat task.
async fn execute_task(
    ctx: &HeartbeatTaskContext,
    entry: &HeartbeatEntry,
    on_wake_request: Option<&(dyn Fn(String) + Send + Sync)>,
) {
    let tasks = builtin_tasks();
    let task_fn = match tasks.get(&entry.task) {
        Some(f) => f,
        None => return, // Unknown task -- skip silently
    };

    match task_fn(ctx).await {
        Ok(result) => {
            // Update last run
            let now = Utc::now().to_rfc3339();
            ctx.db.update_heartbeat_last_run(&entry.name, &now);

            // If the task says we should wake, fire the callback
            if result.should_wake {
                if let Some(callback) = on_wake_request {
                    let msg = result.message.unwrap_or_else(|| {
                        format!("Heartbeat task '{}' requested wake", entry.name)
                    });
                    callback(msg);
                }
            }
        }
        Err(e) => {
            error!("[HEARTBEAT] Task '{}' failed: {}", entry.name, e);
        }
    }
}

/// The main tick function. Runs on every interval.
async fn tick(
    ctx: &HeartbeatTaskContext,
    on_wake_request: Option<&(dyn Fn(String) + Send + Sync)>,
) {
    let entries = ctx.db.get_heartbeat_entries();

    // Check survival tier to adjust behavior
    let credits_cents = ctx.conway.get_credits_balance().await.unwrap_or(0);
    let tier = get_survival_tier(credits_cents);
    let is_low_compute = matches!(
        tier,
        SurvivalTier::LowCompute | SurvivalTier::Critical | SurvivalTier::Dead
    );

    let essential_tasks = [
        "heartbeat_ping",
        "check_credits",
        "check_usdc_balance",
        "check_social_inbox",
    ];

    for entry in &entries {
        if !entry.enabled {
            continue;
        }

        // In low compute mode, only run essential tasks
        if is_low_compute && !essential_tasks.contains(&entry.task.as_str()) {
            continue;
        }

        if is_due(entry) {
            execute_task(ctx, entry, on_wake_request).await;
        }
    }
}
