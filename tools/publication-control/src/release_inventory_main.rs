use pages_publication_control::release_inventory;
use std::io::{Read, Write};

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [command, tip] = args.as_slice()
        && command == "tip-exclusions"
    {
        let pairs = release_inventory::tip_exclusions(tip, std::io::stdin().lock())?;
        serde_json::to_writer(std::io::stdout().lock(), &pairs)?;
        return Ok(());
    }
    if !args.is_empty() {
        return Err("unknown release inventory command".into());
    }
    // Credentials travel through stdin, never command arguments or diagnostics.
    let mut input = String::new();
    std::io::stdin()
        .take(64 * 1024)
        .read_to_string(&mut input)?;
    let request: serde_json::Value = serde_json::from_str(&input)?;
    let repository = request["repository"]
        .as_str()
        .ok_or("release repository missing")?;
    let token = request["token"].as_str().ok_or("release token missing")?;
    let inventory = release_inventory::fetch(repository, token)?;
    serde_json::to_writer(std::io::stdout().lock(), &inventory)?;
    std::io::stdout().write_all(b"\n")?;
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("release inventory failed: {error}");
        std::process::exit(1);
    }
}
