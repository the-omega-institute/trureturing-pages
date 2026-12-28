use pages_publication_control::observation_read;
use std::io::{Read, Write};

fn run() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().nth(1).as_deref() == Some("--recover-served-pair") {
        let result = observation_read::recover_served_pair(std::io::stdin().lock())?;
        serde_json::to_writer(std::io::stdout().lock(), &result)?;
        return Ok(());
    }
    let mut input = Vec::new();
    std::io::stdin()
        .take(64 * 1024 + 1)
        .read_to_end(&mut input)?;
    if input.len() > 64 * 1024 {
        return Err("observation read input exceeds bound".into());
    }
    let request: serde_json::Value = serde_json::from_slice(&input)?;
    let result = observation_read::fetch(
        request["repository"].as_str().ok_or("repository missing")?,
        request["path"].as_str().ok_or("path missing")?,
        request["token"].as_str().ok_or("token missing")?,
    )?;
    serde_json::to_writer(std::io::stdout().lock(), &result)?;
    std::io::stdout().write_all(b"\n")?;
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("observation read failed: {error}");
        std::process::exit(1);
    }
}
