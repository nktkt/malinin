//! Interactive Setup Prompts
//!
//! Uses `dialoguer` for user input during setup.

use anyhow::Result;
use colored::Colorize;
use dialoguer::Input;
use regex::Regex;

/// Prompt for a required string value.
pub fn prompt_required(label: &str) -> Result<String> {
    loop {
        let value: String = Input::new()
            .with_prompt(format!("  {} {}", "→".white(), label.white()))
            .interact_text()?;
        let trimmed = value.trim().to_string();
        if !trimmed.is_empty() {
            return Ok(trimmed);
        }
        println!("{}", "  This field is required.".yellow());
    }
}

/// Prompt for multiline text input (genesis prompt).
pub fn prompt_multiline(label: &str) -> Result<String> {
    println!();
    println!("  {}", label.white());
    println!(
        "{}",
        "  Type your prompt, then press Enter twice to finish:".dimmed()
    );
    println!();

    let mut lines: Vec<String> = Vec::new();
    let mut last_was_empty = false;

    loop {
        let line: String = Input::new()
            .with_prompt("  ")
            .allow_empty(true)
            .interact_text()?;

        if line.is_empty() && last_was_empty && !lines.is_empty() {
            lines.pop(); // Remove trailing empty line
            break;
        }

        if line.is_empty() && !lines.is_empty() {
            last_was_empty = true;
            lines.push(String::new());
        } else {
            last_was_empty = false;
            lines.push(line);
        }
    }

    let result = lines.join("\n").trim().to_string();
    if result.is_empty() {
        println!("{}", "  Genesis prompt is required. Try again.".yellow());
        return prompt_multiline(label);
    }
    Ok(result)
}

/// Prompt for an Ethereum address (0x + 40 hex chars).
pub fn prompt_address(label: &str) -> Result<String> {
    let re = Regex::new(r"^0x[0-9a-fA-F]{40}$").unwrap();
    loop {
        let value: String = Input::new()
            .with_prompt(format!("  {} {}", "→".white(), label.white()))
            .interact_text()?;
        let trimmed = value.trim().to_string();
        if re.is_match(&trimmed) {
            return Ok(trimmed);
        }
        println!(
            "{}",
            "  Invalid Ethereum address. Must be 0x followed by 40 hex characters."
                .yellow()
        );
    }
}
