use pages_publication_control::{
    health::{PAGES, Reader},
    publication_queue,
};
use reqwest::{blocking::Client, redirect::Policy};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{Read, Write},
    time::Duration,
};

struct GitHub {
    client: Client,
    token: String,
}
impl Reader for GitHub {
    fn get(&mut self, path: &str) -> Result<Value, String> {
        if !path.starts_with(&format!("repos/{PAGES}/actions/runs/")) {
            return Err("foreign continuation read".into());
        }
        let response = self
            .client
            .get(format!("https://api.github.com/{path}"))
            .bearer_auth(&self.token)
            .send()
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        response
            .take(4 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > 4 * 1024 * 1024 {
            return Err("continuation read exceeds byte bound".into());
        }
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())
    }
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("select") => {
            let file = args.get(2).ok_or("plan path required")?;
            let mut bytes = Vec::new();
            fs::File::open(file)?
                .take(4 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() > 4 * 1024 * 1024 {
                return Err("release plan exceeds byte bound".into());
            }
            let decision = publication_queue::select(&serde_json::from_slice(&bytes)?)?;
            if decision["refresh_current"] == false {
                let mut output = fs::OpenOptions::new()
                    .append(true)
                    .open(env::var("GITHUB_OUTPUT")?)?;
                for key in ["should_build", "release_digest", "source_commit", "rebuild"] {
                    let value = decision[key]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| decision[key].to_string());
                    writeln!(output, "{key}={value}")?;
                }
            }
            println!("{decision}");
        }
        Some("wake") => {
            if env::var("GITHUB_REPOSITORY")? != PAGES
                || env::var("GITHUB_REF")? != "refs/heads/dev"
            {
                return Err("foreign reconciliation wake-up".into());
            }
            let mut api = GitHub {
                client: Client::builder()
                    .timeout(Duration::from_secs(30))
                    .redirect(Policy::none())
                    .user_agent("pages-publication-queue")
                    .build()?,
                token: env::var("GH_TOKEN")?,
            };
            let should_wake = match env::var("GITHUB_EVENT_NAME")?.as_str() {
                "schedule" | "workflow_dispatch" => true,
                "workflow_run" => {
                    let event: Value =
                        serde_json::from_slice(&fs::read(env::var("GITHUB_EVENT_PATH")?)?)?;
                    let id = event["workflow_run"]["id"]
                        .as_u64()
                        .ok_or("trigger run missing")?;
                    publication_queue::deployed(&mut api, id)?
                }
                _ => return Err("unsupported reconciliation event".into()),
            };
            if should_wake {
                // Never replay a dispatch after uncertain transport. The next
                // hourly wake-up recovers without an unbounded retry chain.
                api.client.post(format!("https://api.github.com/repos/{PAGES}/actions/workflows/pages.yml/dispatches"))
                    .bearer_auth(&api.token).header("Content-Type","application/json")
                    .body(json!({"ref":"dev","inputs":{"reconcile":"true"}}).to_string())
                    .send()?.error_for_status()?;
            }
            let report = json!({"requested":should_wake,"limit":1,"receipt":false,
                "reason":if should_wake {"bounded reconciliation wake-up"} else {"no successful deploy; continuation stopped"}});
            println!("{report}");
            if let Ok(path) = env::var("GITHUB_STEP_SUMMARY") {
                writeln!(
                    fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(path)?,
                    "Pages publication queue: {report}"
                )?;
            }
        }
        _ => return Err("expected select or wake".into()),
    }
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("::error::Pages publication queue failed: {error}");
        std::process::exit(1);
    }
}
