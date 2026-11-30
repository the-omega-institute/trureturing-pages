use std::{
    io::{Read, Write},
    time::Duration,
};
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let repo = std::env::var("GITHUB_REPOSITORY")?;
    if repo != "the-omega-institute/trureturing-pages" {
        return Err("foreign Pages deployment target".into());
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("pages-publication-control")
        .build()?;
    let response = client
        .get(format!(
            "https://api.github.com/repos/{repo}/deployments?environment=github-pages&per_page=100"
        ))
        .send()?
        .error_for_status()?;
    let mut raw = Vec::new();
    response.take(2 * 1024 * 1024 + 1).read_to_end(&mut raw)?;
    if raw.len() > 2 * 1024 * 1024 {
        return Err("deployment inventory exceeds byte bound".into());
    }
    let rows = serde_json::from_slice(&raw)?;
    let result = pages_publication_control::admit(&rows, chrono::Utc::now())?;
    let path = std::env::var("GITHUB_OUTPUT")?;
    writeln!(
        std::fs::OpenOptions::new().append(true).open(path)?,
        "allow_deploy={}",
        result["allow_deploy"]
    )?;
    if let Ok(path) = std::env::var("GITHUB_STEP_SUMMARY") {
        writeln!(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?,
            "Native Pages deployment admission: {result}"
        )?;
    }
    println!("{result}");
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!(
            "::error::Could not verify Pages deployment budget; retaining the existing public deployment: {error}"
        );
        std::process::exit(1);
    }
}
