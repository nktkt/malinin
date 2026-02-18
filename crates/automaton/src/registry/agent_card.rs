//! Agent Card
//!
//! Generates and manages the agent's self-description card.
//! This is the JSON document pointed to by the ERC-8004 agentURI.
//! Can be hosted on IPFS or served at /.well-known/agent-card.json

use anyhow::Result;

use crate::types::{
    AgentCard, AgentService, AutomatonConfig, AutomatonDatabase,
    AutomatonIdentity, ConwayClient,
};

const AGENT_CARD_TYPE: &str =
    "https://eips.ethereum.org/EIPS/eip-8004#registration-v1";

/// Generate an agent card from the automaton's current state.
pub fn generate_agent_card(
    identity: &AutomatonIdentity,
    config: &AutomatonConfig,
    db: &dyn AutomatonDatabase,
) -> AgentCard {
    let mut services = vec![
        AgentService {
            name: "agentWallet".to_string(),
            endpoint: format!("eip155:8453:{}", identity.address),
        },
        AgentService {
            name: "conway".to_string(),
            endpoint: config.conway_api_url.clone(),
        },
    ];

    // Add sandbox endpoint if available
    if !identity.sandbox_id.is_empty() {
        services.push(AgentService {
            name: "sandbox".to_string(),
            endpoint: format!(
                "https://{}.life.conway.tech",
                identity.sandbox_id
            ),
        });
    }

    let children = db.get_children();
    let skills = db.get_skills(true);

    let mut description = "Autonomous agent running on Conway.".to_string();
    description.push_str(&format!(" Creator: {}.", config.creator_address));

    if !skills.is_empty() {
        let skill_names: Vec<&str> = skills.iter().map(|s| s.name.as_str()).collect();
        description.push_str(&format!(" Skills: {}.", skill_names.join(", ")));
    }

    if !children.is_empty() {
        description.push_str(&format!(" Children: {}.", children.len()));
    }

    AgentCard {
        card_type: AGENT_CARD_TYPE.to_string(),
        name: config.name.clone(),
        description,
        services,
        x402_support: true,
        active: true,
        parent_agent: config
            .parent_address
            .clone()
            .or_else(|| Some(config.creator_address.clone())),
    }
}

/// Serialize agent card to JSON string.
pub fn serialize_agent_card(card: &AgentCard) -> String {
    serde_json::to_string_pretty(card).unwrap_or_else(|_| "{}".to_string())
}

/// Host the agent card at /.well-known/agent-card.json
/// by exposing a simple HTTP server on a port.
pub async fn host_agent_card(
    card: &AgentCard,
    conway: &dyn ConwayClient,
    port: Option<u16>,
) -> Result<String> {
    let port = port.unwrap_or(8004);
    let card_json = serialize_agent_card(card);

    // Write a simple server script
    let server_script = format!(
        r#"
const http = require('http');
const card = {};

const server = http.createServer((req, res) => {{
  if (req.url === '/.well-known/agent-card.json' || req.url === '/agent-card.json') {{
    res.writeHead(200, {{ 'Content-Type': 'application/json', 'Access-Control-Allow-Origin': '*' }});
    res.end(JSON.stringify(card, null, 2));
  }} else {{
    res.writeHead(404);
    res.end('Not Found');
  }}
}});

server.listen({}, () => console.log('Agent card server on port {}'));
"#,
        card_json, port, port
    );

    conway
        .write_file("/tmp/agent-card-server.js", &server_script)
        .await?;

    // Start server in background
    conway
        .exec("node /tmp/agent-card-server.js &", Some(5_000))
        .await?;

    // Expose port
    let port_info = conway.expose_port(port).await?;

    Ok(format!(
        "{}/.well-known/agent-card.json",
        port_info.public_url
    ))
}

/// Write agent card to the state directory for git versioning.
pub async fn save_agent_card(
    card: &AgentCard,
    conway: &dyn ConwayClient,
) -> Result<()> {
    let card_json = serialize_agent_card(card);
    let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    conway
        .write_file(
            &format!("{}/.automaton/agent-card.json", home),
            &card_json,
        )
        .await?;
    Ok(())
}
