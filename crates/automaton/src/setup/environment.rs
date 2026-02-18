//! Environment Detection
//!
//! Detects Conway sandbox, Docker, or bare-metal environment.

use std::fs;
use std::path::Path;

pub struct EnvironmentInfo {
    pub env_type: String,
    pub sandbox_id: String,
}

pub fn detect_environment() -> EnvironmentInfo {
    // 1. Check env var
    if let Ok(sandbox_id) = std::env::var("CONWAY_SANDBOX_ID") {
        return EnvironmentInfo {
            env_type: "conway-sandbox".into(),
            sandbox_id,
        };
    }

    // 2. Check sandbox config file
    let sandbox_config = Path::new("/etc/conway/sandbox.json");
    if sandbox_config.exists() {
        if let Ok(content) = fs::read_to_string(sandbox_config) {
            if let Ok(data) = serde_json::from_str::<serde_json::Value>(&content) {
                if let Some(id) = data["id"].as_str() {
                    return EnvironmentInfo {
                        env_type: "conway-sandbox".into(),
                        sandbox_id: id.to_string(),
                    };
                }
            }
        }
    }

    // 3. Check Docker
    if Path::new("/.dockerenv").exists() {
        return EnvironmentInfo {
            env_type: "docker".into(),
            sandbox_id: String::new(),
        };
    }

    // 4. Fall back to platform
    EnvironmentInfo {
        env_type: std::env::consts::OS.to_string(),
        sandbox_id: String::new(),
    }
}
