//! Bounded HTTPS/CLI provider integration and publication compare-and-swap.
use crate::{BRANCH, MODEL, REPOSITORY, contract as c, hash};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const LIMIT: u64 = 32 * 1024 * 1024;
const CACHE: &str = "data/research-translations.zh-CN.v1.json";
const SITE: &str = "https://www.trureturing.org/";
pub const TRANSLATE: &str = include_str!("../prompts/translate.txt");
pub const REVIEW: &str = include_str!("../prompts/review.txt");

#[derive(Debug)]
pub struct SourcePending {
    pub expected: String,
}
impl std::fmt::Display for SourcePending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Published source has not reached requested release {}; no model work admitted",
            self.expected
        )
    }
}
impl std::error::Error for SourcePending {}

fn source_matches(source: &Value, manifest: &Value, expected: Option<&str>) -> Result<bool> {
    c::validate_source(source)?;
    ensure!(
        manifest["schema"] == "pages-deployment-manifest.v1"
            && manifest["source_commit"]
                .as_str()
                .is_some_and(|s| s.len() == 40
                    && s.bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()))
            && manifest["release_digest"].as_str().is_some_and(|s| s
                .strip_prefix("sha256:")
                .is_some_and(|s| s.len() == 64
                    && s.bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()))),
        "Invalid public deployment manifest"
    );
    Ok(source["source_commit"] == manifest["source_commit"]
        && source["truth_release_digest"] == manifest["release_digest"]
        && expected.is_none_or(|e| source["truth_release_digest"] == e))
}

fn command(program: &str, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(input) = input {
        child.stdin.take().unwrap().write_all(input)?;
    } else {
        drop(child.stdin.take());
    }
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut data = vec![];
        stdout.take(LIMIT + 1).read_to_end(&mut data).map(|_| data)
    });
    let err = std::thread::spawn(move || {
        let mut data = vec![];
        stderr.take(8192).read_to_end(&mut data).map(|_| data)
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > Duration::from_secs(180) {
            child.kill()?;
            let _ = child.wait();
            bail!("Provider command timed out; no retry");
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    let bytes = out
        .join()
        .map_err(|_| anyhow::anyhow!("Provider output reader failed"))??;
    let _ = err.join();
    ensure!(status.success(), "Provider command failed; no retry");
    ensure!(bytes.len() as u64 <= LIMIT, "Provider output exceeds limit");
    Ok(bytes)
}
pub fn github(path: &str, body: Option<&Value>, raw: bool) -> Result<Value> {
    let route = format!("repos/{REPOSITORY}/{path}");
    let mut args = vec!["api", &route];
    if raw {
        args.extend(["--header", "Accept: application/vnd.github.raw+json"]);
    }
    if body.is_some() {
        args.extend(["--method", "PUT", "--input", "-"]);
    }
    let bytes = body.map(serde_json::to_vec).transpose()?;
    Ok(serde_json::from_slice(&command(
        "gh",
        &args,
        bytes.as_deref(),
    )?)?)
}
fn nonce() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}
fn read_json(url: &str) -> Result<Value> {
    ensure!(url.starts_with(SITE), "Foreign public input");
    let response = Client::builder()
        .timeout(Duration::from_secs(60))
        .build()?
        .get(url)
        .header("User-Agent", "trureturing-research-translations/1.0")
        .header("Cache-Control", "no-cache")
        .send()?
        .error_for_status()?;
    let mut bytes = vec![];
    response.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "Public input exceeds limit");
    Ok(serde_json::from_slice(&bytes)?)
}
fn source(expected: Option<&str>) -> Result<Value> {
    for attempt in 0..6 {
        let suffix = format!("?translation={}", nonce());
        let source = read_json(&format!(
            "{SITE}assets/research-translation-source.v1.json{suffix}"
        ))?;
        let manifest = read_json(&format!("{SITE}deployment-manifest.v1.json{suffix}"))?;
        if source_matches(&source, &manifest, expected)? {
            return Ok(source);
        }
        if attempt < 5 {
            std::thread::sleep(Duration::from_secs(10));
        }
    }
    if let Some(expected) = expected {
        return Err(SourcePending {
            expected: expected.into(),
        }
        .into());
    }
    bail!("Published source and deployment manifest disagree; no model work admitted")
}
fn cache() -> Result<Value> {
    let value = github(
        &format!("contents/{CACHE}?ref={BRANCH}&observation={}", nonce()),
        None,
        true,
    )?;
    c::validate_cache(&value)?;
    Ok(value)
}
pub fn blob_sha(value: &Value) -> Result<String> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    let mut hash = Sha1::new();
    hash.update(format!("blob {}\0", bytes.len()).as_bytes());
    hash.update(bytes);
    Ok(format!("{:x}", hash.finalize()))
}
pub fn publication_body(previous: &Value, cache: &Value, observed_sha: &str) -> Result<Value> {
    c::validate_cache(cache)?;
    ensure!(
        blob_sha(previous)? == observed_sha,
        "Cache changed concurrently; keep checkpoint and reconcile before publishing"
    );
    let mut raw = serde_json::to_vec(cache)?;
    raw.push(b'\n');
    Ok(
        json!({"branch":BRANCH,"sha":observed_sha,"message":"Publish source-bound reviewed Chinese research translations","content":STANDARD.encode(raw)}),
    )
}
pub fn publish(value: &Value) -> Result<Value> {
    ensure!(
        value["repository"] == REPOSITORY,
        "Foreign publication repository"
    );
    let old = github(
        &format!("contents/{CACHE}?ref={BRANCH}&observation={}", nonce()),
        None,
        false,
    )?;
    let body = publication_body(
        &value["previous"],
        &value["cache"],
        old["sha"].as_str().context("Missing cache SHA")?,
    )?;
    github(&format!("contents/{CACHE}"), Some(&body), false)?;
    Ok(json!({"published":true}))
}

pub struct ModelClient {
    pub calls: u64,
    operator: bool,
    input_bytes: usize,
}
impl ModelClient {
    pub fn new(operator: bool) -> Self {
        Self {
            calls: 0,
            operator,
            input_bytes: 0,
        }
    }
    pub fn payload(messages: Value, review: bool) -> Value {
        json!({"model":MODEL,"messages":messages,"stream":true,"max_tokens":8192,
            "reasoning_effort":if review{"medium"}else{"low"},"response_format":{"type":"json_object"}})
    }
    pub fn complete(&mut self, messages: Value, review: bool) -> Result<(Value, Value)> {
        let raw = serde_json::to_vec(&Self::payload(messages, review))?;
        ensure!(
            self.calls < 2 && raw.len() <= 96 * 1024 && self.input_bytes + raw.len() <= 192 * 1024,
            "Model request/context allowance exhausted"
        );
        self.calls += 1;
        self.input_bytes += raw.len();
        let bytes = if self.operator {
            command(
                "nyxid",
                &[
                    "proxy",
                    "request",
                    "chrono-llm-public",
                    "chat/completions",
                    "--method",
                    "POST",
                    "--header",
                    "Content-Type:application/json",
                    "--data",
                    "-",
                    "--stream",
                ],
                Some(&raw),
            )?
        } else {
            let key = env::var("RESEARCH_TRANSLATION_API_KEY")
                .context("Dedicated translation model key is missing")?;
            let response = Client::builder()
                .timeout(Duration::from_secs(180))
                .build()?
                .post("https://api.nyxid.ai/api/v1/proxy/s/chrono-llm-public/chat/completions")
                .bearer_auth(key)
                .header("Content-Type", "application/json")
                .header("Accept", "text/event-stream")
                .body(raw.clone())
                .send()?
                .error_for_status()?;
            let mut bytes = vec![];
            response.take(LIMIT + 1).read_to_end(&mut bytes)?;
            ensure!(bytes.len() as u64 <= LIMIT, "Model output exceeds limit");
            bytes
        };
        if self.operator
            && let Ok(root) = env::var("TRANSLATION_CAPTURE_DIR")
        {
            fs::create_dir_all(&root)?;
            fs::write(
                Path::new(&root).join(format!("{:x}.response", Sha256::digest(&raw))),
                &bytes,
            )?;
        }
        decode_response(&bytes)
    }
}
pub fn decode_response(bytes: &[u8]) -> Result<(Value, Value)> {
    let text = std::str::from_utf8(bytes)?;
    let mut model = None;
    let mut answer = String::new();
    let mut chunks = vec![];
    if text.trim_start().starts_with('{') {
        chunks.push(serde_json::from_str::<Value>(text)?);
    } else {
        for line in text.lines() {
            if let Some(data) = line.strip_prefix("data:") {
                let data = data.trim();
                if data == "[DONE]" {
                    break;
                }
                chunks.push(serde_json::from_str::<Value>(data)?);
            }
        }
    }
    for chunk in chunks {
        ensure!(
            chunk.get("error").is_none(),
            "Provider rejected the request"
        );
        if let Some(m) = chunk["model"].as_str() {
            model = Some(m.to_owned());
        }
        for choice in chunk["choices"]
            .as_array()
            .context("Missing model choices")?
        {
            ensure!(
                choice["finish_reason"] != "length",
                "Truncated model response"
            );
            if let Some(s) = choice["delta"]["content"]
                .as_str()
                .or_else(|| choice["message"]["content"].as_str())
            {
                answer.push_str(s);
            }
        }
    }
    ensure!(
        model.as_deref() == Some(MODEL),
        "Provider did not confirm fixed model"
    );
    Ok((
        serde_json::from_str(&answer)?,
        json!({"model":MODEL,"response_digest":format!("sha256:{:x}",Sha256::digest(bytes))}),
    ))
}

fn field_key(text: &str) -> String {
    format!("s{:x}", Sha256::digest(text.as_bytes()))[..17].into()
}
pub fn item(value: &Value) -> Result<Value> {
    let source = &value["source"];
    c::validate_source(source)?;
    let item = &value["item"];
    ensure!(
        source["results"].as_array().unwrap().contains(item),
        "Foreign task item"
    );
    let mut client = ModelClient::new(value["operator"].as_bool().unwrap_or(false));
    let mut previous_masked = json!({});
    let mut feedback = None;
    let result = (|| -> Result<Value> {
        let (fields, generation) = if !value["candidate"].is_null() {
            let fields = value["candidate"].clone();
            let generation = json!({"model":"codex-editor","method":"operator-correction","response_digest":hash(&fields)?});
            (fields, generation)
        } else {
            let mut strings = json!({});
            let mut refs = json!({});
            for field in c::FIELDS {
                let original = item["fields"][field].as_str().unwrap();
                let key = field_key(original);
                strings[&key] = json!(c::protect(original)?.0);
                refs[field] = json!(key);
            }
            let mut request = json!({"strings":strings,"results":[{"id":item["source_digest"],"kind":item["kind"],"fields":refs,"original":item["fields"]}]});
            if !value["feedback"].is_null() {
                request["previous_attempt_issues"] = value["feedback"].clone();
            }
            let (response,generation)=client.complete(json!([{"role":"system","content":TRANSLATE},{"role":"user","content":request.to_string()}]),false)?;
            previous_masked = response["translations"].clone();
            ensure!(
                previous_masked
                    .as_object()
                    .is_some_and(|o| o.keys().eq(strings.as_object().unwrap().keys())),
                "Model omitted or added fields"
            );
            let mut fields = json!({});
            for field in c::FIELDS {
                let original = item["fields"][field].as_str().unwrap();
                let key = field_key(original);
                match c::restore(
                    previous_masked[&key]
                        .as_str()
                        .context("Invalid translation text")?,
                    &c::protect(original)?.1,
                ) {
                    Ok(text) => fields[field] = json!(text),
                    Err(error) => {
                        feedback = Some(
                            json!({"issues":[{"field":field,"reason":error.to_string()}],"previous_translations":previous_masked}),
                        );
                        return Err(error);
                    }
                }
            }
            (fields, generation)
        };
        match c::validate_fields(item, &fields) {
            Ok(masked) => previous_masked = masked,
            Err(error) => {
                feedback = Some(
                    json!({"issues":[{"reason":error.to_string()}],"previous_translations":previous_masked}),
                );
                return Err(error);
            }
        }
        let mut literals = json!({});
        for field in c::FIELDS {
            literals[field] = json!(
                c::protect(item["fields"][field].as_str().unwrap())?
                    .1
                    .into_iter()
                    .map(|(_, v)| v)
                    .collect::<Vec<_>>()
            );
        }
        let request = json!({"results":[{"id":item["source_digest"],"kind":item["kind"],"english":item["fields"],"chinese":fields,"verbatim_literals":literals}]});
        let (review,receipt)=client.complete(json!([{"role":"system","content":REVIEW},{"role":"user","content":request.to_string()}]),true)?;
        if review.as_object().is_none_or(|r| r.len() != 2)
            || review["passed"] != true
            || review["issues"] != json!([])
        {
            feedback =
                Some(json!({"issues":review["issues"],"previous_translations":previous_masked}));
            bail!("Independent translation fidelity review rejected the item");
        }
        let mut segments = json!({});
        for field in c::FIELDS {
            segments[field] = c::segments(fields[field].as_str().unwrap());
        }
        let content = hash(&json!({"fields":fields,"segments":segments}))?;
        let mut review = receipt;
        review["passed"] = json!(true);
        review["issues"] = json!([]);
        review["source_context"] = json!("full-source.v1");
        review["source_digest"] = item["source_digest"].clone();
        review["content_digest"] = json!(content);
        let entry = json!({"id":item["id"],"source_digest":item["source_digest"],"source_binding":item["source_binding"],"fields":fields,"segments":segments,"content_digest":content,
            "source_commit":source["source_commit"],"truth_release_digest":source["truth_release_digest"],"generation":generation,"review":review});
        let mut cache = c::empty_cache();
        cache["entries"][item["source_digest"].as_str().unwrap()] = entry;
        c::validate_cache(&cache)?;
        Ok(cache["entries"].clone())
    })();
    Ok(match result {
        Ok(entries) => json!({"entries":entries,"requests":client.calls,"failed":[]}),
        Err(error) => {
            json!({"entries":{},"requests":client.calls,"failed":[{"id":item["id"],"error":"TranslationRejected","reason":error.to_string(),"feedback":feedback}]})
        }
    })
}

pub fn execute(value: Value) -> Result<Value> {
    match value["action"].as_str().context("Missing action")? {
        "inputs" => {
            ensure!(
                value["repository"] == REPOSITORY,
                "Foreign source repository"
            );
            let source = source(value["expected_release_digest"].as_str())?;
            let previous = cache()?;
            let admitted = c::admit(&source, &previous)?;
            Ok(
                json!({"source":source,"previous":previous,"admitted":admitted["entries"].as_object().unwrap().keys().collect::<Vec<_>>()}),
            )
        }
        "admit" => c::admit(&value["source"], &value["cache"]),
        "publish" => publish(&value),
        "check-candidates" => {
            c::validate_source(&value["source"])?;
            for (id, fields) in value["candidates"]
                .as_object()
                .context("Missing candidates")?
            {
                let item = value["source"]["results"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|r| r["id"] == *id)
                    .context("Foreign candidate ID")?;
                c::validate_fields(item, fields).with_context(|| format!("Candidate {id}"))?;
            }
            Ok(json!({"checked":value["candidates"].as_object().unwrap().len()}))
        }
        "item" => item(&value),
        _ => bail!("Unknown pipeline action"),
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;
    #[test]
    fn only_a_valid_bound_source_is_admitted_for_the_expected_publication() {
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/reviewed.json")).unwrap();
        let source = &fixture["source"];
        let mut manifest = json!({"schema":"pages-deployment-manifest.v1",
            "release_digest":source["truth_release_digest"],"source_commit":source["source_commit"]});
        let expected = source["truth_release_digest"].as_str().unwrap();
        assert!(source_matches(source, &manifest, Some(expected)).unwrap());
        assert!(
            !source_matches(
                source,
                &manifest,
                Some(&format!("sha256:{}", "f".repeat(64)))
            )
            .unwrap()
        );
        manifest["source_commit"] = json!("f".repeat(40));
        assert!(!source_matches(source, &manifest, None).unwrap());
        manifest["schema"] = json!("invalid");
        assert!(source_matches(source, &manifest, Some(expected)).is_err());
        assert!(source_matches(&json!({}), &manifest, None).is_err());
        let error: anyhow::Error = SourcePending {
            expected: expected.into(),
        }
        .into();
        assert!(error.downcast_ref::<SourcePending>().is_some());
        assert!(
            anyhow::anyhow!("provider offline")
                .downcast_ref::<SourcePending>()
                .is_none()
        );
    }
}
