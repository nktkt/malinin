//! Conway Automaton CLI - Creator Tools
//!
//! Creator-facing CLI for interacting with an automaton.

use anyhow::Result;
use clap::{Parser, Subcommand};

mod commands;

#[derive(Parser)]
#[command(name = "automaton-cli", about = "Conway Automaton CLI - Creator Tools")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Show automaton status
    Status,
    /// View automaton logs
    Logs {
        /// Number of recent turns to show
        #[arg(long, default_value = "20")]
        tail: u32,
    },
    /// Transfer Conway credits
    Fund {
        /// Amount to transfer (dollars or cents if >= 100)
        amount: String,
        /// Destination address (defaults to automaton's own address)
        #[arg(long)]
        to: Option<String>,
    },
    /// Send a social message to an agent
    Send {
        /// Destination address
        to_address: String,
        /// Message text
        message: Vec<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Status => commands::status::run()?,
        Commands::Logs { tail } => commands::logs::run(tail)?,
        Commands::Fund { amount, to } => commands::fund::run(&amount, to.as_deref()).await?,
        Commands::Send {
            to_address,
            message,
        } => {
            let msg = message.join(" ");
            commands::send::run(&to_address, &msg).await?;
        }
    }

    Ok(())
}
