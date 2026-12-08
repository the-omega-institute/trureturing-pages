//! Project reviewed translations for an already verified generated release.
use anyhow::{Result, ensure};
use pages_translation_agent::contract;
use serde_json::Value;
use std::io::{Read, Write};

fn run() -> Result<()> {
    let mut raw = vec![];
    std::io::stdin()
        .take(32 * 1024 * 1024 + 1)
        .read_to_end(&mut raw)?;
    ensure!(
        raw.len() <= 32 * 1024 * 1024,
        "Projection input exceeds bound"
    );
    let input: Value = serde_json::from_slice(&raw)?;
    let projected =
        contract::project_for_deployment(&input["source"], &input["cache"], &input["deployment"])?;
    serde_json::to_writer(std::io::stdout(), &projected)?;
    std::io::stdout().write_all(b"\n")?;
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Translation projection failed: {error}");
        std::process::exit(1);
    }
}
