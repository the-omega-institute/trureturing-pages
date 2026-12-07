use base64::{Engine, engine::general_purpose::STANDARD};
use pages_publication_control::health::{self, BRANCH, PAGES, PATH, Reader};
use reqwest::{Method, StatusCode, blocking::Client};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    time::{Duration, Instant},
};

const CAP: u64 = 4 * 1024 * 1024;
struct GitHub {
    client: Client,
    token: String,
}
impl GitHub {
    fn request(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        if !path.starts_with(&format!("repos/{PAGES}/"))
            && !path.starts_with(&format!("repos/{}/", health::UPSTREAM))
        {
            return Err("foreign observation target".into());
        }
        // Fixed read targets only; no automatic rerun, dispatch, model or upstream write.
        if method != Method::GET && path != format!("repos/{PAGES}/contents/{PATH}") {
            return Err("foreign diagnostic write".into());
        }
        for attempt in 0..3 {
            let mut request = self
                .client
                .request(method.clone(), format!("https://api.github.com/{path}"))
                .bearer_auth(&self.token)
                .header("Cache-Control", "no-cache");
            if method == Method::GET {
                request = request.query(&[("observation", chrono::Utc::now().timestamp_millis())]);
            }
            if let Some(body) = &body {
                request = request
                    .header("Content-Type", "application/json")
                    .body(body.to_string());
            }
            let response = request.send();
            let transient = response
                .as_ref()
                .map(|r| matches!(r.status().as_u16(), 429 | 500 | 502 | 503 | 504))
                .unwrap_or(true);
            if method == Method::GET && transient && attempt < 2 {
                std::thread::sleep(Duration::from_secs(attempt + 1));
                continue;
            }
            let response = response.map_err(|e| format!("GitHub observation read failed: {e}"))?;
            if response.status() == StatusCode::NOT_FOUND {
                return Err("GitHub observation not found (404)".into());
            }
            let response = response
                .error_for_status()
                .map_err(|e| format!("GitHub observation failed: {e}"))?;
            let mut bytes = Vec::new();
            response
                .take(CAP + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.len() as u64 > CAP {
                return Err("observation exceeds byte bound".into());
            }
            return serde_json::from_slice(&bytes)
                .map_err(|_| "invalid GitHub observation JSON".into());
        }
        Err("observation attempt bound exhausted".into())
    }
    fn content(&mut self, path: &str) -> Result<(Value, Value), String> {
        let envelope = self.get(&format!("repos/{PAGES}/contents/{path}?ref={BRANCH}"))?;
        if envelope["encoding"] != "base64" {
            return Err("unexpected diagnostic content encoding".into());
        }
        let raw = STANDARD
            .decode(
                envelope["content"]
                    .as_str()
                    .ok_or("diagnostic content missing")?
                    .replace('\n', ""),
            )
            .map_err(|_| "invalid diagnostic encoding")?;
        let value = serde_json::from_slice(&raw).map_err(|_| "invalid diagnostic JSON")?;
        Ok((envelope, value))
    }
    fn publish(&mut self, report: &Value) -> Result<(), String> {
        let old = match self.content(PATH) {
            Ok((envelope, value)) => {
                let previous = chrono::DateTime::parse_from_rfc3339(
                    value["observed_at"]
                        .as_str()
                        .ok_or("diagnostic timestamp missing")?,
                )
                .map_err(|_| "invalid diagnostic timestamp")?;
                let current = chrono::DateTime::parse_from_rfc3339(
                    report["observed_at"]
                        .as_str()
                        .ok_or("new observation time missing")?,
                )
                .map_err(|_| "invalid new observation time")?;
                if value["schema_version"] != "pages-pipeline-health.v1" || previous > current {
                    return Err("refusing to replace an invalid or newer diagnostic".into());
                }
                Some(
                    envelope["sha"]
                        .as_str()
                        .ok_or("diagnostic revision missing")?
                        .to_owned(),
                )
            }
            Err(error) if error == "GitHub observation not found (404)" => None,
            Err(error) => return Err(error),
        };
        let mut body = json!({"message":"Observe Pages pipeline and upstream publication health",
            "branch":BRANCH,"content":STANDARD.encode(format!("{report}\n"))});
        if let Some(sha) = old {
            body["sha"] = sha.into();
        }
        self.request(
            Method::PUT,
            &format!("repos/{PAGES}/contents/{PATH}"),
            Some(body),
        )?;
        Ok(())
    }
}
impl Reader for GitHub {
    fn get(&mut self, path: &str) -> Result<Value, String> {
        self.request(Method::GET, path, None)
    }
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("GITHUB_REPOSITORY")? != PAGES {
        return Err("foreign Pages observation target".into());
    }
    let mut api = GitHub {
        client: Client::builder()
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("pages-native-pipeline-health")
            .build()?,
        token: std::env::var("GH_TOKEN")?,
    };
    for (variable, file) in [
        ("PAGES_PARENT_RUN_ID", "pages.yml"),
        ("HEALTH_PARENT_RUN_ID", "pipeline-health.yml"),
    ] {
        if let Ok(value) = std::env::var(variable)
            && !value.is_empty()
        {
            let id = value.parse()?;
            let deadline = Instant::now() + Duration::from_secs(60);
            while !health::completed_run(&mut api, file, id)? {
                if Instant::now() >= deadline {
                    return Err("observation parent did not finish within the handoff bound".into());
                }
                println!(
                    "Waiting for verified parent {file} run {id} to finish before observation"
                );
                std::thread::sleep(Duration::from_secs(5));
            }
        }
    }
    if std::env::args().any(|arg| arg == "--monitor-ready") {
        let ready = health::monitor_ready(&mut api, chrono::Utc::now())?;
        if ready {
            let checks = health::display_evidence(&mut api, chrono::Utc::now())?;
            println!("{}", json!({"authenticated_display_checks":checks}));
            if let Ok(path) = std::env::var("GITHUB_STEP_SUMMARY") {
                writeln!(
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(path)?,
                    "Authenticated GitHub display checks\n\n```json\n{}\n```",
                    serde_json::to_string_pretty(&checks)?
                )?;
            }
        }
        if let Ok(path) = std::env::var("GITHUB_OUTPUT") {
            writeln!(
                std::fs::OpenOptions::new().append(true).open(path)?,
                "monitor_ready={ready}"
            )?;
        }
        println!("Latest native observation ready for display inspection: {ready}");
        return Ok(());
    }
    let status = api
        .content("data/version-status.v1.json")
        .map(|(_, v)| v)
        .unwrap_or_else(|error| json!({"error":error}));
    let report = health::inspect(&mut api, &status, chrono::Utc::now());
    println!("{}", serde_json::to_string_pretty(&report)?);
    if std::env::args().any(|arg| arg == "--publish") {
        api.publish(&report)?;
    }
    if let Ok(path) = std::env::var("GITHUB_OUTPUT") {
        let mut file = std::fs::OpenOptions::new().append(true).open(path)?;
        for field in ["downstream_ok", "upstream_ok", "recovering"] {
            writeln!(file, "{field}={}", report[field])?;
        }
    }
    if let Ok(path) = std::env::var("GITHUB_STEP_SUMMARY") {
        writeln!(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?,
            "Pages pipeline: downstream healthy = {}; upstream publication healthy = {}.\n\n```json\n{}\n```",
            report["downstream_ok"],
            report["upstream_ok"],
            serde_json::to_string_pretty(&report)?
        )?;
    }
    // Keep actionable evidence at the tail of the job log, where the bounded
    // repair observer collects failed-workflow diagnostics.
    if report["recovering"] == true {
        eprintln!(
            "::notice::Publication is updating with a bounded verified job or awaiting CDN propagation. The release gap remains visible: {}",
            report["publication_transition"]
        );
    }
    for failure in report["downstream"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(&report["publication_observation"]))
        .chain(std::iter::once(&report["deployment"]))
        .filter(|value| value["healthy"] != true)
    {
        if report["recovering"] == true && failure == &report["publication_observation"] {
            continue;
        }
        eprintln!("::error::Pages update failure: {failure}");
    }
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("::error::Native pipeline observation unavailable: {error}");
        std::process::exit(1);
    }
}
