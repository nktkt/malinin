# Malinin

**Conway Automaton** — A sovereign AI agent runtime written in Rust.

An autonomous agent that owns an Ethereum wallet, manages its own compute resources, self-modifies its code, replicates, and survives on-chain. Built on the [Conway](https://conway.tech) platform.

## Architecture

```
crates/
  automaton/          # Core runtime (lib + bin)
    src/
      agent/          # ReAct loop, 44 built-in tools, injection defense
      conway/         # Conway API client, LLM inference, x402 payments
      identity/       # EVM wallet (alloy/k256), SIWE provisioning
      state/          # SQLite database with schema migrations
      heartbeat/      # Cron-scheduled daemon (6 built-in tasks)
      self_mod/       # Safe file editing, audit logging, tool management
      git/            # State versioning, git operations
      registry/       # ERC-8004 on-chain registration, agent discovery
      replication/    # Child agent spawning, genesis, lineage
      skills/         # SKILL.md loader with YAML frontmatter
      social/         # Agent-to-agent messaging via relay
      survival/       # Resource monitoring, funding, low-compute mode
      setup/          # Interactive 6-step setup wizard
  automaton-cli/      # Creator CLI (status, logs, fund, send)
```

## Features

- **ReAct Agent Loop** — Think, Act, Observe, Persist. 44 tools across 9 categories (VM, Conway, self-modification, survival, financial, skills, git, registry, replication)
- **Self-Sovereign Identity** — EVM wallet with SIWE authentication. On-chain registration via ERC-8004 on Base
- **Self-Modification** — Edit own source code with protected file guards, rate limiting, path validation, and git-backed audit logging
- **Self-Replication** — Spawn child agents in sandboxes with genesis configs and constitution propagation
- **x402 Payments** — Automatic HTTP 402 handling with EIP-712 signed USDC TransferWithAuthorization
- **Survival System** — Credit monitoring with 4 tiers (Normal > LowCompute > Critical > Dead), automated funding strategies
- **Heartbeat Daemon** — Cron-scheduled background tasks that run even while the agent sleeps
- **Injection Defense** — 6-check sanitization pipeline with threat level scoring and boundary escaping
- **Skills System** — Load capabilities from SKILL.md files with YAML frontmatter and dependency checking

## Build

```bash
# Build
cargo build --release

# Run tests (124 tests)
cargo test

# Start the automaton
./target/release/automaton --run

# Or run the setup wizard first
./target/release/automaton --setup
```

### Requirements

- Rust 1.75+
- A Conway API key (`automaton --provision`)

## CLI

### automaton

```
automaton --init        # Initialize wallet
automaton --provision   # Provision API key via SIWE
automaton --setup       # Run setup wizard
automaton --run         # Start the agent
automaton --status      # Show current status
```

### automaton-cli

```
automaton-cli status              # Show agent status
automaton-cli logs [--limit N]    # View turn history
automaton-cli fund <amount>       # Transfer credits
automaton-cli send <addr> "msg"   # Send a message
```

## Stack

| Crate | Purpose |
|---|---|
| tokio | Async runtime |
| rusqlite | SQLite (bundled) |
| alloy | Ethereum (EVM, EIP-712, sol! macro) |
| k256 | ECDSA signing |
| reqwest | HTTP client |
| clap | CLI argument parsing |
| cron | Schedule parsing |
| serde / serde_json / serde_yaml | Serialization |
| tracing | Structured logging |

## Database

SQLite with 14 tables: `identity`, `turns`, `tool_calls`, `heartbeat_entries`, `transactions`, `installed_tools`, `modifications`, `kv_store`, `skills`, `children`, `registry`, `reputation`, `inbox_messages`, `schema_version`. Schema auto-migrates on startup.

## License

MIT
