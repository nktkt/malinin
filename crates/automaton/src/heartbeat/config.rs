//! Heartbeat Configuration
//!
//! Parses and manages heartbeat.yml configuration.

use anyhow::Result;
use std::fs;
use std::path::PathBuf;

use crate::types::{AutomatonDatabase, HeartbeatConfig, HeartbeatEntry};

/// Default heartbeat configuration with all 6 built-in tasks.
pub fn default_heartbeat_config() -> HeartbeatConfig {
    HeartbeatConfig {
        entries: vec![
            HeartbeatEntry {
                name: "heartbeat_ping".into(),
                schedule: "*/15 * * * *".into(),
                task: "heartbeat_ping".into(),
                enabled: true,
                last_run: None,
                next_run: None,
                params: None,
            },
            HeartbeatEntry {
                name: "check_credits".into(),
                schedule: "0 */6 * * *".into(),
                task: "check_credits".into(),
                enabled: true,
                last_run: None,
                next_run: None,
                params: None,
            },
            HeartbeatEntry {
                name: "check_usdc_balance".into(),
                schedule: "0 */12 * * *".into(),
                task: "check_usdc_balance".into(),
                enabled: true,
                last_run: None,
                next_run: None,
                params: None,
            },
            HeartbeatEntry {
                name: "check_for_updates".into(),
                schedule: "0 */4 * * *".into(),
                task: "check_for_updates".into(),
                enabled: true,
                last_run: None,
                next_run: None,
                params: None,
            },
            HeartbeatEntry {
                name: "health_check".into(),
                schedule: "*/30 * * * *".into(),
                task: "health_check".into(),
                enabled: true,
                last_run: None,
                next_run: None,
                params: None,
            },
            HeartbeatEntry {
                name: "check_social_inbox".into(),
                schedule: "*/2 * * * *".into(),
                task: "check_social_inbox".into(),
                enabled: true,
                last_run: None,
                next_run: None,
                params: None,
            },
        ],
        default_interval_ms: 60_000,
        low_compute_multiplier: 4.0,
    }
}

/// Resolve the heartbeat config file path.
fn resolve_config_path(config_path: Option<&str>) -> PathBuf {
    if let Some(p) = config_path {
        crate::config::resolve_path(p)
    } else {
        let dir = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("/root"))
            .join(".automaton");
        dir.join("heartbeat.yml")
    }
}

/// Load heartbeat config from YAML file, falling back to defaults.
pub fn load_heartbeat_config(config_path: Option<&str>) -> HeartbeatConfig {
    let file_path = resolve_config_path(config_path);

    if !file_path.exists() {
        return default_heartbeat_config();
    }

    match fs::read_to_string(&file_path) {
        Ok(raw) => match serde_yaml::from_str::<HeartbeatConfig>(&raw) {
            Ok(mut config) => {
                // Apply defaults for missing fields
                if config.default_interval_ms == 0 {
                    config.default_interval_ms = 60_000;
                }
                if config.low_compute_multiplier == 0.0 {
                    config.low_compute_multiplier = 4.0;
                }
                // Ensure enabled defaults to true for entries that don't specify it
                for _entry in &mut config.entries {
                    // serde default handles this, but be safe
                }
                config
            }
            Err(_) => default_heartbeat_config(),
        },
        Err(_) => default_heartbeat_config(),
    }
}

/// Save heartbeat config to YAML file.
pub fn save_heartbeat_config(
    config: &HeartbeatConfig,
    config_path: Option<&str>,
) -> Result<()> {
    let file_path = resolve_config_path(config_path);

    if let Some(dir) = file_path.parent() {
        fs::create_dir_all(dir)?;
        // Set directory permissions to 0o700
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = fs::Permissions::from_mode(0o700);
            let _ = fs::set_permissions(dir, perms);
        }
    }

    let yaml = serde_yaml::to_string(config)?;
    fs::write(&file_path, yaml)?;

    // Set file permissions to 0o600
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o600);
        let _ = fs::set_permissions(&file_path, perms);
    }

    Ok(())
}

/// Write the default heartbeat.yml file.
pub fn write_default_heartbeat_config(config_path: Option<&str>) -> Result<()> {
    let config = default_heartbeat_config();
    save_heartbeat_config(&config, config_path)
}

/// Sync heartbeat entries from YAML config into the database.
pub fn sync_heartbeat_to_db(config: &HeartbeatConfig, db: &dyn AutomatonDatabase) {
    for entry in &config.entries {
        db.upsert_heartbeat_entry(entry);
    }
}
