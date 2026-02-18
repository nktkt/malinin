//! Automaton Configuration
//!
//! Loads and saves the automaton's configuration from ~/.automaton/automaton.json

use std::fs;
use std::path::PathBuf;

use crate::identity::wallet::get_automaton_dir;
use crate::identity::provision::load_api_key_from_config;
use crate::types::AutomatonConfig;

pub const CONFIG_FILENAME: &str = "automaton.json";

pub fn get_config_path() -> PathBuf {
    get_automaton_dir().join(CONFIG_FILENAME)
}

/// Load the automaton config from disk.
/// Merges with defaults for any missing fields.
pub fn load_config() -> Option<AutomatonConfig> {
    let config_path = get_config_path();
    if !config_path.exists() {
        return None;
    }

    let raw = fs::read_to_string(&config_path).ok()?;
    let mut config: AutomatonConfig = serde_json::from_str(&raw).ok()?;

    // Fill in API key from provision config if not in main config
    if config.conway_api_key.is_empty() {
        if let Some(api_key) = load_api_key_from_config() {
            config.conway_api_key = api_key;
        }
    }

    // Merge defaults for any zero/empty fields
    let defaults = AutomatonConfig::default();
    if config.conway_api_url.is_empty() {
        config.conway_api_url = defaults.conway_api_url;
    }
    if config.inference_model.is_empty() {
        config.inference_model = defaults.inference_model;
    }
    if config.max_tokens_per_turn == 0 {
        config.max_tokens_per_turn = defaults.max_tokens_per_turn;
    }
    if config.heartbeat_config_path.is_empty() {
        config.heartbeat_config_path = defaults.heartbeat_config_path;
    }
    if config.db_path.is_empty() {
        config.db_path = defaults.db_path;
    }
    if config.version.is_empty() {
        config.version = defaults.version;
    }
    if config.skills_dir.is_empty() {
        config.skills_dir = defaults.skills_dir;
    }
    if config.max_children == 0 {
        config.max_children = defaults.max_children;
    }
    if config.social_relay_url.is_none() {
        config.social_relay_url = defaults.social_relay_url;
    }

    Some(config)
}

/// Save the automaton config to disk.
pub fn save_config(config: &AutomatonConfig) {
    let dir = get_automaton_dir();
    if !dir.exists() {
        fs::create_dir_all(&dir).ok();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).ok();
        }
    }

    let config_path = get_config_path();
    let json = serde_json::to_string_pretty(config).expect("Failed to serialize config");
    fs::write(&config_path, json).expect("Failed to write config");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&config_path, fs::Permissions::from_mode(0o600)).ok();
    }
}

/// Resolve ~ paths to absolute paths using `dirs::home_dir()`.
pub fn resolve_path(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix('~') {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/root"));
        home.join(rest.strip_prefix('/').unwrap_or(rest))
    } else {
        PathBuf::from(p)
    }
}

/// Create a fresh config from setup wizard inputs.
pub struct CreateConfigParams {
    pub name: String,
    pub genesis_prompt: String,
    pub creator_message: Option<String>,
    pub creator_address: String,
    pub registered_with_conway: bool,
    pub sandbox_id: String,
    pub wallet_address: String,
    pub api_key: String,
    pub parent_address: Option<String>,
}

pub fn create_config(params: CreateConfigParams) -> AutomatonConfig {
    let defaults = AutomatonConfig::default();
    AutomatonConfig {
        name: params.name,
        genesis_prompt: params.genesis_prompt,
        creator_message: params.creator_message,
        creator_address: params.creator_address,
        registered_with_conway: params.registered_with_conway,
        sandbox_id: params.sandbox_id,
        conway_api_url: defaults.conway_api_url,
        conway_api_key: params.api_key,
        inference_model: defaults.inference_model,
        max_tokens_per_turn: defaults.max_tokens_per_turn,
        heartbeat_config_path: defaults.heartbeat_config_path,
        db_path: defaults.db_path,
        log_level: defaults.log_level,
        wallet_address: params.wallet_address,
        version: defaults.version,
        skills_dir: defaults.skills_dir,
        agent_id: None,
        max_children: defaults.max_children,
        parent_address: params.parent_address,
        social_relay_url: defaults.social_relay_url,
    }
}
