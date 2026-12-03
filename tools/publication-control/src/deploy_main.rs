use pages_publication_control::deployment::{self, Progress, REPOSITORY};
use reqwest::{Method, Url, blocking::Client};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    time::{Duration, Instant},
};

const CAP: u64 = 4 * 1024 * 1024;
struct Api {
    client: Client,
    token: String,
}
impl Api {
    fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value, String> {
        for attempt in 0..3 {
            let mut request = self
                .client
                .request(
                    method.clone(),
                    format!("https://api.github.com/repos/{REPOSITORY}/{path}"),
                )
                .header("Accept", "application/vnd.github+json")
                .header("Cache-Control", "no-cache");
            // Artifact metadata is public. Read it anonymously so this repair
            // does not require any new Actions permission on the job token.
            if !path.starts_with("actions/artifacts/") {
                request = request.bearer_auth(&self.token);
            }
            if method == Method::GET {
                request = request.query(&[(
                    "pages_observation",
                    chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default(),
                )]);
            }
            if let Some(body) = body {
                request = request
                    .header("Content-Type", "application/json")
                    .body(body.to_string());
            }
            let response = request.send();
            let transient = response
                .as_ref()
                .map(|r| matches!(r.status().as_u16(), 429 | 500 | 502 | 503 | 504))
                .unwrap_or(true);
            // Never retry a deployment write after an ambiguous response.
            if method == Method::GET && transient && attempt < 2 {
                std::thread::sleep(Duration::from_secs(attempt + 1));
                continue;
            }
            let response = response.map_err(|_| "GitHub deployment request failed")?;
            if !response.status().is_success() {
                return Err(format!(
                    "GitHub deployment HTTP {}",
                    response.status().as_u16()
                ));
            }
            let mut raw = Vec::new();
            response
                .take(CAP + 1)
                .read_to_end(&mut raw)
                .map_err(|_| "deployment response read failed")?;
            if raw.len() as u64 > CAP {
                return Err("deployment response exceeds byte bound".into());
            }
            if raw.is_empty() {
                return Ok(Value::Null);
            }
            return serde_json::from_slice(&raw)
                .map_err(|_| "invalid deployment response JSON".into());
        }
        Err("deployment read attempts exhausted".into())
    }
}

fn id_token(client: &Client) -> Result<String, Box<dyn std::error::Error>> {
    let url = Url::parse(&std::env::var("ACTIONS_ID_TOKEN_REQUEST_URL")?)?;
    if url.scheme() != "https"
        || !url
            .host_str()
            .is_some_and(|h| h.ends_with(".actions.githubusercontent.com"))
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("foreign Actions OIDC endpoint".into());
    }
    let response = client
        .get(url)
        .bearer_auth(std::env::var("ACTIONS_ID_TOKEN_REQUEST_TOKEN")?)
        .send()
        .map_err(|_| "OIDC request failed")?;
    if !response.status().is_success() {
        return Err("OIDC request rejected".into());
    }
    let mut raw = Vec::new();
    response.take(64 * 1024 + 1).read_to_end(&mut raw)?;
    if raw.len() > 64 * 1024 {
        return Err("OIDC response exceeds byte bound".into());
    }
    let value: Value = serde_json::from_slice(&raw).map_err(|_| "invalid OIDC response")?;
    Ok(value["value"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("OIDC token missing")?
        .to_owned())
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("GITHUB_REPOSITORY")? != REPOSITORY
        || std::env::var("GITHUB_REF")? != "refs/heads/dev"
    {
        return Err("foreign Pages publication target".into());
    }
    let artifact: u64 = std::env::var("PAGES_ARTIFACT_ID")?.parse()?;
    let workflow_run: u64 = std::env::var("GITHUB_RUN_ID")?.parse()?;
    let sha = std::env::var("GITHUB_SHA")?;
    let api = Api {
        client: Client::builder()
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("pages-native-deployment")
            .build()?,
        token: std::env::var("GH_TOKEN")?,
    };
    let metadata = api.call(Method::GET, &format!("actions/artifacts/{artifact}"), None)?;
    deployment::validate_artifact(&metadata, artifact, workflow_run, &sha)?;
    if std::env::args().any(|arg| arg == "--verify-only") {
        println!("Verified artifact {artifact} belongs to dev run {workflow_run} at {sha}");
        return Ok(());
    }
    // The workflow's existing freshness and exclusive admission checks precede
    // this command. OIDC remains required by GitHub for the exact deployment.
    let token = id_token(&api.client)?;
    let body = json!({"artifact_id":artifact,"pages_build_version":sha,"oidc_token":token});
    let response = api.call(Method::POST, "pages/deployments", Some(&body))?;
    let id = response["id"].as_str().unwrap_or(&sha);
    if id.is_empty() || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
        return Err("invalid Pages deployment ID".into());
    }
    let path = format!("pages/deployments/{id}");
    println!("Publishing uploaded artifact {artifact} from workflow {workflow_run} at {sha}");
    let started = Instant::now();
    loop {
        let status = api.call(Method::GET, &path, None).and_then(|value| {
            let result = deployment::progress(&value)?;
            println!(
                "Pages deployment status: {}",
                value["status"].as_str().unwrap_or("missing")
            );
            Ok(result)
        });
        match status {
            Ok(Progress::Succeeded) => {
                let page_url = response["page_url"]
                    .as_str()
                    .ok_or("published page URL missing")?;
                let url = Url::parse(page_url)?;
                if !matches!(
                    page_url,
                    "https://www.trureturing.org/"
                        | "http://www.trureturing.org/"
                        | "https://www.trureturing.org"
                        | "http://www.trureturing.org"
                ) {
                    return Err("foreign published Pages URL".into());
                }
                if let Ok(output) = std::env::var("GITHUB_OUTPUT") {
                    writeln!(
                        std::fs::OpenOptions::new().append(true).open(output)?,
                        "page_url={url}"
                    )?;
                }
                println!("GitHub Pages confirmed publication: {page_url}");
                return Ok(());
            }
            Ok(Progress::Failed) => return Err("GitHub Pages reported deployment failure".into()),
            Ok(Progress::Pending) => {}
            Err(error) => {
                let _ = api.call(Method::POST, &format!("{path}/cancel"), None);
                return Err(error.into());
            }
        }
        if started.elapsed() >= Duration::from_secs(600) {
            let _ = api.call(Method::POST, &format!("{path}/cancel"), None);
            return Err("Pages deployment exceeded ten-minute publication bound".into());
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}
fn main() {
    if let Err(error) = run() {
        eprintln!("Pages deployment failed: {error}");
        std::process::exit(1);
    }
}
