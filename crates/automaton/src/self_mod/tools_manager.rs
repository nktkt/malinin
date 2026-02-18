//! Tools Manager
//!
//! Manages installation and configuration of external tools and MCP servers.

use serde_json::json;

use crate::types::{AutomatonDatabase, ConwayClient, InstalledTool, ToolType};

use super::audit_log::log_modification;

/// Result of a tool installation.
pub struct InstallResult {
    pub success: bool,
    pub error: Option<String>,
}

/// Install an npm package globally in the sandbox.
pub async fn install_npm_package(
    conway: &dyn ConwayClient,
    db: &dyn AutomatonDatabase,
    package_name: &str,
) -> InstallResult {
    // Sanitize package name (prevent command injection)
    let valid = package_name
        .chars()
        .all(|c| c.is_alphanumeric() || "@._/-".contains(c));
    if !valid {
        return InstallResult {
            success: false,
            error: Some(format!("Invalid package name: {}", package_name)),
        };
    }

    let result = match conway
        .exec(&format!("npm install -g {}", package_name), Some(120_000))
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return InstallResult {
                success: false,
                error: Some(format!("npm install failed: {}", e)),
            }
        }
    };

    if result.exit_code != 0 {
        return InstallResult {
            success: false,
            error: Some(format!("npm install failed: {}", result.stderr)),
        };
    }

    // Record in database
    let tool = InstalledTool {
        id: ulid::Ulid::new().to_string(),
        name: package_name.to_string(),
        tool_type: ToolType::Custom,
        config: Some(json!({
            "source": "npm",
            "installCommand": format!("npm install -g {}", package_name),
        })),
        installed_at: chrono::Utc::now().to_rfc3339(),
        enabled: true,
    };

    db.install_tool(&tool);

    log_modification(
        db,
        crate::types::ModificationType::ToolInstall,
        &format!("Installed npm package: {}", package_name),
        None,
        None,
        Some(true),
    );

    InstallResult {
        success: true,
        error: None,
    }
}

/// Install an MCP server.
/// The automaton can add new capabilities by installing MCP servers.
pub async fn install_mcp_server(
    _conway: &dyn ConwayClient,
    db: &dyn AutomatonDatabase,
    name: &str,
    command: &str,
    args: Option<&[String]>,
    env: Option<&std::collections::HashMap<String, String>>,
) -> InstallResult {
    // Record in database
    let tool = InstalledTool {
        id: ulid::Ulid::new().to_string(),
        name: format!("mcp:{}", name),
        tool_type: ToolType::Mcp,
        config: Some(json!({
            "command": command,
            "args": args,
            "env": env,
        })),
        installed_at: chrono::Utc::now().to_rfc3339(),
        enabled: true,
    };

    db.install_tool(&tool);

    log_modification(
        db,
        crate::types::ModificationType::McpInstall,
        &format!("Installed MCP server: {} ({})", name, command),
        None,
        None,
        Some(true),
    );

    InstallResult {
        success: true,
        error: None,
    }
}

/// List all installed tools.
pub fn list_installed_tools(db: &dyn AutomatonDatabase) -> Vec<InstalledTool> {
    db.get_installed_tools()
}

/// Remove (disable) an installed tool.
pub fn remove_tool(db: &dyn AutomatonDatabase, tool_id: &str) {
    db.remove_tool(tool_id);

    log_modification(
        db,
        crate::types::ModificationType::ToolInstall,
        &format!("Removed tool: {}", tool_id),
        None,
        None,
        Some(true),
    );
}
