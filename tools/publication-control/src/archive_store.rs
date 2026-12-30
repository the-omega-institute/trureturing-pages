//! Append immutable history to an isolated Git reference; keep Pages below 1 GB.
use crate::{
    archive_cache,
    deployment::REPOSITORY,
    observation_read::{self, HISTORY, HISTORY_DIR, RECEIPTS, ReadError, attempts},
    public_inputs,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Method, blocking::Client};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::Path,
    time::Duration,
};

pub const MAP_PATH: &str = "data/pages-archive-locations.v1.json";
const INDEX_PATH: &str = "archive-index.v1.json";
const ARCHIVE_REF: &str = "notes/pages-archives";
const SCHEMA: &str = "pages-archive-locations.v1";
const PUBLIC_CAP: u64 = 1_000_000_000;
const OBJECT_CAP: u64 = 100_000_000;
const ARCHITECTURE_CAP: u64 = 16 * 1024 * 1024;
// Covers the longest valid object paths and the complete gzip catalog.
pub(crate) const MAP_CAP: u64 = 12 * 1024 * 1024;
const ARCHIVE_OBJECT_CAP: usize = 32_000;
const CATALOG_CAP: usize = 10_000;
const BATCH_CAP: u64 = 256 * 1024 * 1024;
const PUBLIC_BASE: &str = "https://www.trureturing.org/";

fn hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
pub fn git_blob(raw: &[u8]) -> String {
    let mut hash = Sha1::new();
    hash.update(format!("blob {}\0", raw.len()).as_bytes());
    hash.update(raw);
    format!("{:x}", hash.finalize())
}
fn verify(path: &str, raw: &[u8]) -> Result<(), String> {
    if raw.len() as u64 > OBJECT_CAP
        || format!("{:x}", Sha256::digest(raw)) != archive_cache::coordinate(path)?
    {
        return Err("immutable archive bytes failed verification".into());
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub commit: String,
    pub blob: String,
    pub digest: String,
    pub bytes: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Locations {
    pub schema_version: String,
    pub repository: String,
    pub objects: BTreeMap<String, Location>,
    #[serde(default)]
    pub public_inputs: BTreeMap<String, public_inputs::Payload>,
}
impl Locations {
    fn empty() -> Self {
        Self {
            schema_version: SCHEMA.into(),
            repository: REPOSITORY.into(),
            objects: BTreeMap::new(),
            public_inputs: BTreeMap::new(),
        }
    }
    fn validate(&self) -> Result<(), String> {
        if self.schema_version != SCHEMA || self.repository != REPOSITORY {
            return Err("invalid Pages archive locations".into());
        }
        check_object_count(self.objects.len())?;
        for (path, item) in &self.objects {
            if item.digest != format!("sha256:{}", archive_cache::coordinate(path)?)
                || !hex(&item.commit, 40)
                || !hex(&item.blob, 40)
                || item.bytes == 0
                || item.bytes > OBJECT_CAP
            {
                return Err("invalid archive location binding".into());
            }
        }
        if self.public_inputs.len() > CATALOG_CAP {
            return Err("public input catalog exceeds bound".into());
        }
        for (digest, item) in &self.public_inputs {
            item.validate()?;
            if digest != &item.digest || !self.objects.contains_key(&item.artifact) {
                return Err("public input catalog has no verified archive location".into());
            }
        }
        Ok(())
    }
    fn encode(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let mut raw = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        raw.push(b'\n');
        if raw.len() as u64 > MAP_CAP {
            return Err("archive locations exceed bound".into());
        }
        Ok(raw)
    }
}
fn decode_locations(raw: &[u8]) -> Result<Locations, String> {
    if raw.len() as u64 > MAP_CAP {
        return Err("archive locations exceed bound".into());
    }
    let value: Locations =
        serde_json::from_slice(raw).map_err(|_| "invalid archive locations JSON")?;
    value.validate()?;
    Ok(value)
}
fn raw_url(commit: &str, path: &str) -> Result<String, String> {
    if !hex(commit, 40) || (path != INDEX_PATH && archive_cache::coordinate(path).is_err()) {
        return Err("foreign archive object coordinate".into());
    }
    Ok(format!(
        "https://raw.githubusercontent.com/{REPOSITORY}/{commit}/{path}"
    ))
}
fn public_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("trureturing-pages-archive/1.0")
        .build()
        .map_err(|e| e.to_string())
}
fn read_url(
    client: &Client,
    url: &str,
    cap: u64,
    optional: bool,
) -> Result<Option<Vec<u8>>, String> {
    read_url_metered(client, url, cap, optional, &mut Transfer::new(u64::MAX))
}
// Meter the wire body, including partial reads on retries, separately from
// the expanded size. A preview can have less than one object's budget left.
struct Transfer {
    bytes: u64,
    limit: u64,
}
impl Transfer {
    fn new(limit: u64) -> Self {
        Self { bytes: 0, limit }
    }
    fn read(&mut self, body: impl Read, cap: u64) -> Result<Vec<u8>, ReadError> {
        let available = self.limit.saturating_sub(self.bytes);
        let mut raw = vec![];
        let result = body.take(cap.min(available) + 1).read_to_end(&mut raw);
        self.bytes = self.bytes.saturating_add(raw.len() as u64);
        if self.bytes > self.limit {
            return Err(ReadError::Permanent(
                "preview transfer exceeds budget".into(),
            ));
        }
        result.map_err(|_| ReadError::Transient("interrupted archive body".into()))?;
        Ok(raw)
    }
}
fn decode_transport(raw: Vec<u8>, encoding: &str, cap: u64) -> Result<Vec<u8>, ReadError> {
    if raw.len() as u64 > cap {
        return Err(ReadError::Permanent(
            "archive transfer exceeds byte bound".into(),
        ));
    }
    let decoded = match encoding {
        "identity" => raw,
        "gzip" => {
            let mut decoded = vec![];
            flate2::read::GzDecoder::new(raw.as_slice())
                .take(cap + 1)
                .read_to_end(&mut decoded)
                .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::UnexpectedEof {
                        ReadError::Transient("interrupted archive HTTP gzip body".into())
                    } else {
                        ReadError::Permanent("invalid archive HTTP gzip body".into())
                    }
                })?;
            decoded
        }
        _ => {
            return Err(ReadError::Permanent(
                "unsupported archive HTTP content encoding".into(),
            ));
        }
    };
    if decoded.len() as u64 > cap {
        return Err(ReadError::Permanent(
            "archive expansion exceeds byte bound".into(),
        ));
    }
    Ok(decoded)
}
fn read_url_metered(
    client: &Client,
    url: &str,
    cap: u64,
    optional: bool,
    transferred: &mut Transfer,
) -> Result<Option<Vec<u8>>, String> {
    attempts(
        || {
            if transferred.bytes >= transferred.limit {
                return Err(ReadError::Permanent(
                    "preview transfer budget exhausted".into(),
                ));
            }
            let response = client
                .get(url)
                .header("Accept-Encoding", "gzip")
                .header("Cache-Control", "no-cache")
                .send()
                .map_err(|_| ReadError::Transient("archive request failed".into()))?;
            let status = response.status().as_u16();
            if optional && status == 404 {
                return Ok(None);
            }
            if matches!(status, 429 | 500 | 502 | 503 | 504) {
                return Err(ReadError::Transient(format!("archive HTTP {status}")));
            }
            if status != 200 {
                return Err(ReadError::Permanent(format!("archive HTTP {status}")));
            }
            let encoding = response
                .headers()
                .get(reqwest::header::CONTENT_ENCODING)
                .map(|value| value.to_str())
                .transpose()
                .map_err(|_| ReadError::Permanent("invalid archive HTTP encoding header".into()))?
                .unwrap_or("identity")
                .trim()
                .to_ascii_lowercase();
            let raw = transferred.read(response, cap)?;
            decode_transport(raw, &encoding, cap).map(Some)
        },
        std::thread::sleep,
    )
}
pub fn fetch_public(base: &str, path: &str) -> Result<Vec<u8>, String> {
    fetch_metered(base, path).map(|(raw, _)| raw)
}
pub fn fetch_report(base: &str, path: &str) -> Result<Value, String> {
    let (raw, network_bytes) = fetch_metered(base, path)?;
    Ok(json!({"payload_base64":STANDARD.encode(raw),"network_bytes":network_bytes}))
}
fn fetch_metered(base: &str, path: &str) -> Result<(Vec<u8>, u64), String> {
    let immutable = archive_cache::coordinate(path).is_ok();
    if !immutable && !public_inputs::logical_path(path) {
        return Err("foreign public input coordinate".into());
    }
    let base = reqwest::Url::parse(base).map_err(|_| "invalid archive base")?;
    if base.as_str() != PUBLIC_BASE {
        return Err("foreign archive source".into());
    }
    let client = public_client()?;
    let mut transferred = Transfer::new(u64::MAX);
    if !immutable {
        let mut url = base
            .join(public_inputs::MAP_PATH)
            .map_err(|e| e.to_string())?;
        url.query_pairs_mut().append_pair(
            "observation",
            &chrono::Utc::now()
                .timestamp_nanos_opt()
                .unwrap_or_default()
                .to_string(),
        );
        let map = read_url_metered(
            &client,
            url.as_str(),
            public_inputs::MAP_CAP,
            true,
            &mut transferred,
        )?
        .map(|raw| public_inputs::Inputs::decode(&raw))
        .transpose()?;
        if let Some(evidence) = map.as_ref().and_then(|map| map.multipart(path)) {
            let mut raw = Vec::new();
            let mut total = transferred.bytes;
            for item in &evidence.parts {
                let (packed, count) = fetch_metered(base.as_str(), &item.artifact)?;
                raw.extend(public_inputs::decode_payload(&packed, item)?);
                total = total.saturating_add(count);
            }
            evidence.verify(&raw)?;
            return Ok((raw, total));
        }
        if let Some(item) = map.as_ref().and_then(|map| map.objects.get(path)) {
            let (raw, count) = fetch_metered(base.as_str(), &item.artifact)?;
            return Ok((
                public_inputs::decode_payload(&raw, item)?,
                transferred.bytes.saturating_add(count),
            ));
        }
        let raw = read_url_metered(
            &client,
            base.join(path).map_err(|e| e.to_string())?.as_str(),
            public_inputs::DECODED_CAP,
            false,
            &mut transferred,
        )?
        .ok_or("public input missing")?;
        return Ok((raw, transferred.bytes));
    }
    let map = fetch_locations(&client, &base, &mut transferred)?;
    let raw = fetch_immutable(&client, &base, map.as_ref(), path, &mut transferred)?;
    Ok((raw, transferred.bytes))
}

fn fetch_locations(
    client: &Client,
    base: &reqwest::Url,
    transferred: &mut Transfer,
) -> Result<Option<Locations>, String> {
    let mut map_url = base.join(MAP_PATH).map_err(|e| e.to_string())?;
    map_url.query_pairs_mut().append_pair(
        "observation",
        &chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_default()
            .to_string(),
    );
    read_url_metered(client, map_url.as_str(), MAP_CAP, true, transferred)?
        .map(|raw| decode_locations(&raw))
        .transpose()
}
fn fetch_immutable(
    client: &Client,
    base: &reqwest::Url,
    map: Option<&Locations>,
    path: &str,
    transferred: &mut Transfer,
) -> Result<Vec<u8>, String> {
    let cap = if path.starts_with("data/architecture/") {
        ARCHITECTURE_CAP
    } else {
        OBJECT_CAP
    };
    let raw = if let Some(map) = map.filter(|map| !map.objects.is_empty()) {
        let item = map
            .objects
            .get(path)
            .ok_or("published archive location missing")?;
        if item.bytes > cap {
            return Err("archive object exceeds consumer byte bound".into());
        }
        let raw = read_url_metered(
            client,
            &raw_url(&item.commit, path)?,
            cap,
            false,
            transferred,
        )?
        .ok_or("archive object missing")?;
        if raw.len() as u64 != item.bytes || git_blob(&raw) != item.blob {
            return Err("archive Git object failed verification".into());
        }
        raw
    } else {
        read_url_metered(
            client,
            base.join(path).map_err(|e| e.to_string())?.as_str(),
            cap,
            false,
            transferred,
        )?
        .ok_or("archive object missing")?
    };
    verify(path, &raw)?;
    Ok(raw)
}

#[derive(Clone, Debug)]
struct Object {
    path: String,
    blob: String,
    bytes: u64,
}
fn walk(root: &Path) -> Result<Vec<(String, u64)>, String> {
    fn visit(root: &Path, at: &Path, out: &mut Vec<(String, u64)>) -> Result<(), String> {
        let metadata = fs::symlink_metadata(at).map_err(|e| e.to_string())?;
        if metadata.file_type().is_symlink() {
            return Err("Pages files cannot follow symlinks".into());
        }
        if metadata.is_dir() {
            for child in fs::read_dir(at).map_err(|e| e.to_string())? {
                visit(root, &child.map_err(|e| e.to_string())?.path(), out)?;
            }
        } else if metadata.is_file() {
            let path = at
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_str()
                .ok_or("invalid Pages filename")?
                .to_string();
            if path.contains('\\') {
                return Err("ambiguous Pages filename".into());
            }
            out.push((path, metadata.len()));
        } else {
            return Err("unsupported Pages file type".into());
        }
        Ok(())
    }
    let mut out = vec![];
    visit(root, root, &mut out)?;
    out.sort();
    Ok(out)
}

#[derive(Debug, Default)]
struct SiteBudget {
    content_bytes: u64,
    adapter_bytes: u64,
    history_copy_bytes: u64,
}

impl SiteBudget {
    // publish() replaces both maps. Reserve their bounded encodings once,
    // whether the inventory is a fresh build, a retry or the staging input.
    fn upper_bound(&self) -> u64 {
        self.content_bytes
            .saturating_add(self.adapter_bytes)
            .saturating_add(self.history_copy_bytes)
            .saturating_add(MAP_CAP + public_inputs::MAP_CAP)
    }
}

fn objects(site: &Path, verify: bool) -> Result<(BTreeMap<String, Object>, SiteBudget), String> {
    let mut objects = BTreeMap::new();
    let mut budget = SiteBudget::default();
    let inventory = walk(site)?;
    // The public copy exists only in the final artifact. A generated cache
    // must never supply it, and the preflight must charge its full size.
    if inventory
        .iter()
        .any(|(path, _)| path.starts_with(HISTORY_DIR))
    {
        return Err("receipt-specific history path is reserved for Pages staging".into());
    }
    let mut public_files = vec![];
    let mut directories = BTreeMap::<String, u64>::new();
    let mut routes = BTreeSet::new();
    for (path, bytes) in &inventory {
        if let Some(release) = public_inputs::frozen(path) {
            if routes.insert(release) {
                public_inputs::verify_route(site, path)?;
            }
        } else if !matches!(path.as_str(), MAP_PATH | public_inputs::MAP_PATH)
            && archive_cache::coordinate(path).is_err()
            && !public_inputs::candidate(path, *bytes)
        {
            budget.content_bytes = budget
                .content_bytes
                .checked_add(*bytes)
                .ok_or("Pages byte count overflow")?;
            // Budget all tags added by inject_html. Fragments and immutable
            // result cards may receive none. The final count uses real bytes.
            if path.ends_with(".html") {
                budget.adapter_bytes = budget
                    .adapter_bytes
                    .checked_add(public_inputs::adapter_tag(path).len() as u64)
                    .ok_or("Pages adapter byte count overflow")?;
            }
            public_files.push((path.clone(), *bytes));
            let prefix = path.split('/').take(2).collect::<Vec<_>>().join("/");
            *directories.entry(prefix).or_default() += bytes;
        }
    }
    if budget.upper_bound() > PUBLIC_CAP {
        public_files.sort_by_key(|item| std::cmp::Reverse(item.1));
        let mut directories = directories.into_iter().collect::<Vec<_>>();
        directories.sort_by_key(|item| std::cmp::Reverse(item.1));
        return Err(format!(
            "Pages preflight upper bound exceeds 1 GB: {}",
            json!({"public_bytes":budget.content_bytes, "adapter_reserve_bytes":budget.adapter_bytes,
                "map_reserve_bytes":MAP_CAP + public_inputs::MAP_CAP,
                "public_upper_bound_bytes":budget.upper_bound(), "public_limit_bytes":PUBLIC_CAP,
                "largest_public_files":public_files.into_iter().take(12).collect::<Vec<_>>(),
                "largest_public_directories":directories.into_iter().take(12).collect::<Vec<_>>()})
        ));
    }
    // Never displace site content for a diagnostic read. The observer
    // handles a missing copy exactly as it handles a pre-upgrade deployment.
    let size = |name: &str| inventory.iter().find(|(p, _)| p == name).map(|(_, n)| *n);
    if let (Some(history), Some(receipts)) = (size(HISTORY), size(RECEIPTS))
        && history.max(receipts) <= observation_read::CAP
        && history <= PUBLIC_CAP - budget.upper_bound()
    {
        budget.history_copy_bytes = history;
    }
    for (path, bytes) in inventory {
        if archive_cache::coordinate(&path).is_ok() {
            if bytes > OBJECT_CAP {
                return Err(format!("archive object exceeds Git file bound: {path}"));
            }
            let blob = if verify {
                git_blob(&archive_cache::read(site, &path)?.ok_or("archive disappeared")?)
            } else {
                String::new()
            };
            objects.insert(path.clone(), Object { path, blob, bytes });
        }
    }
    check_object_count(objects.len())?;
    Ok((objects, budget))
}

fn check_object_count(count: usize) -> Result<(), String> {
    if count > ARCHIVE_OBJECT_CAP {
        return Err(format!(
            "archive has {count} objects, exceeding the {ARCHIVE_OBJECT_CAP} object bound"
        ));
    }
    Ok(())
}

pub fn plan(site: &Path) -> Result<Value, String> {
    let (objects, budget) = objects(site, false)?;
    Ok(
        json!({"archive_objects":objects.len(),"archive_bytes":objects.values().map(|v|v.bytes).sum::<u64>(),
        "public_bytes":budget.content_bytes,"history_copy_bytes":budget.history_copy_bytes,
        "public_upper_bound_bytes":budget.upper_bound(),"public_limit_bytes":PUBLIC_CAP}),
    )
}

#[derive(Clone)]
struct Api {
    client: Client,
    token: String,
}
impl Api {
    fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        missing: bool,
    ) -> Result<Option<Value>, String> {
        for attempt in 0..3 {
            let mut request = self
                .client
                .request(
                    method.clone(),
                    format!("https://api.github.com/repos/{REPOSITORY}/{path}"),
                )
                .bearer_auth(&self.token)
                .header("Accept", "application/vnd.github+json")
                .header("Cache-Control", "no-cache");
            if method == Method::GET {
                request = request.query(&[(
                    "observation",
                    chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default(),
                )]);
            }
            if let Some(ref body) = body {
                request = request
                    .header("Content-Type", "application/json")
                    .body(body.to_string());
            }
            let result = request.send();
            let transient = result
                .as_ref()
                .map(|r| matches!(r.status().as_u16(), 429 | 500 | 502 | 503 | 504))
                .unwrap_or(true);
            if method == Method::GET && transient && attempt < 2 {
                std::thread::sleep(Duration::from_secs(attempt + 1));
                continue;
            }
            let response =
                result.map_err(|_| format!("archive GitHub {method} {path} request failed"))?;
            let status = response.status().as_u16();
            if missing && status == 404 {
                return Ok(None);
            }
            if !response.status().is_success() {
                return Err(format!("archive GitHub {method} {path} HTTP {status}"));
            }
            let mut raw = vec![];
            response
                .take(2 * MAP_CAP + 1)
                .read_to_end(&mut raw)
                .map_err(|e| e.to_string())?;
            if raw.len() as u64 > 2 * MAP_CAP {
                return Err("archive GitHub response exceeds bound".into());
            }
            return serde_json::from_slice(&raw)
                .map(Some)
                .map_err(|_| "invalid archive GitHub JSON".into());
        }
        Err("archive GitHub read attempts exhausted".into())
    }
    fn required(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        self.call(method, path, body, false)?
            .ok_or("archive GitHub response missing".into())
    }
}
#[derive(Clone, Debug)]
struct TreeFile {
    blob: String,
    bytes: u64,
}
#[derive(Clone)]
struct State {
    head: Option<String>,
    files: BTreeMap<String, TreeFile>,
    locations: Locations,
    index_raw: Option<Vec<u8>>,
}
fn sha(value: &Value) -> Result<String, String> {
    value
        .as_str()
        .filter(|s| hex(s, 40))
        .map(str::to_string)
        .ok_or("invalid archive Git SHA".into())
}
// GitHub truncates recursive tree responses at 7 MB. The archive has a
// fixed layout, so read at most the root, data/ and five verified subtrees.
fn tree_files(
    root: String,
    mut read: impl FnMut(&str) -> Result<Value, String>,
) -> Result<BTreeMap<String, TreeFile>, String> {
    let mut pending = vec![(String::new(), root)];
    let mut directories = BTreeSet::new();
    let mut files = BTreeMap::new();
    while let Some((prefix, tree)) = pending.pop() {
        let value = read(&tree)?;
        if value["truncated"] != false || value["sha"] != tree {
            return Err("incomplete or mismatched archive Git tree".into());
        }
        for item in value["tree"].as_array().ok_or("archive Git tree missing")? {
            let name = item["path"].as_str().ok_or("archive tree path missing")?;
            if name.is_empty() || name.contains('/') {
                return Err("invalid archive Git tree entry name".into());
            }
            let path = format!("{prefix}{name}");
            if item["type"] == "tree"
                && item["mode"] == "040000"
                && (path == "data"
                    || (prefix == "data/" && archive_cache::DIRECTORIES.contains(&name)))
            {
                if !directories.insert(path.clone()) {
                    return Err("duplicate archive Git directory".into());
                }
                pending.push((format!("{path}/"), sha(&item["sha"])?));
                continue;
            }
            if item["type"] != "blob"
                || item["mode"] != "100644"
                || path != INDEX_PATH && archive_cache::coordinate(&path).is_err()
            {
                return Err("foreign file in Pages archive reference".into());
            }
            let bytes = item["size"]
                .as_u64()
                .filter(|v| *v > 0 && *v <= OBJECT_CAP)
                .ok_or("invalid archive Git file size")?;
            let file = TreeFile {
                blob: sha(&item["sha"])?,
                bytes,
            };
            if files.insert(path, file).is_some() {
                return Err("duplicate archive Git file".into());
            }
        }
    }
    check_object_count(files.len() - usize::from(files.contains_key(INDEX_PATH)))?;
    Ok(files)
}

fn load(api: &Api) -> Result<State, String> {
    let Some(reference) = api.call(Method::GET, &format!("git/ref/{ARCHIVE_REF}"), None, true)?
    else {
        return Ok(State {
            head: None,
            files: BTreeMap::new(),
            locations: Locations::empty(),
            index_raw: None,
        });
    };
    let head = sha(&reference["object"]["sha"])?;
    let commit = api.required(Method::GET, &format!("git/commits/{head}"), None)?;
    let tree = sha(&commit["tree"]["sha"])?;
    let files = tree_files(tree, |id| {
        api.required(Method::GET, &format!("git/trees/{id}"), None)
    })?;
    let (locations, index_raw) = if let Some(index) = files.get(INDEX_PATH) {
        let value = api.required(Method::GET, &format!("git/blobs/{}", index.blob), None)?;
        if value["encoding"] != "base64" {
            return Err("invalid archive index encoding".into());
        }
        let encoded = value["content"]
            .as_str()
            .ok_or("archive index content missing")?
            .split_whitespace()
            .collect::<String>();
        let raw = STANDARD
            .decode(encoded)
            .map_err(|_| "invalid archive index content")?;
        if git_blob(&raw) != index.blob {
            return Err("archive index Git digest mismatch".into());
        }
        (decode_locations(&raw)?, Some(raw))
    } else {
        (Locations::empty(), None)
    };
    for (path, item) in &locations.objects {
        if !files
            .get(path)
            .is_some_and(|file| file.blob == item.blob && file.bytes == item.bytes)
        {
            return Err("archive index does not match its Git tree".into());
        }
    }
    Ok(State {
        head: Some(head),
        files,
        locations,
        index_raw,
    })
}
fn pending(local: &BTreeMap<String, Object>, state: &State) -> Result<Vec<Object>, String> {
    let mut out = vec![];
    for object in local.values() {
        if let Some(existing) = state.files.get(&object.path) {
            if existing.blob != object.blob || existing.bytes != object.bytes {
                return Err("conflicting immutable archive object".into());
            }
        } else {
            out.push(object.clone());
        }
    }
    Ok(out)
}
fn extend_locations(
    state: &State,
    local: &BTreeMap<String, Object>,
    mut resolve: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Locations, String> {
    let head = state.head.as_ref().ok_or("archive reference missing")?;
    let mut locations = state.locations.clone();
    for (path, file) in &state.files {
        if path == INDEX_PATH || locations.objects.contains_key(path) {
            continue;
        }
        if let Some(object) = local.get(path) {
            if object.blob != file.blob || object.bytes != file.bytes {
                return Err("archive source conflict".into());
            }
        } else {
            let raw = resolve(path)?;
            verify(path, &raw)?;
            if git_blob(&raw) != file.blob || raw.len() as u64 != file.bytes {
                return Err("unindexed archive Git object mismatch".into());
            }
        }
        locations.objects.insert(
            path.clone(),
            Location {
                commit: head.clone(),
                blob: file.blob.clone(),
                digest: format!("sha256:{}", archive_cache::coordinate(path)?),
                bytes: file.bytes,
            },
        );
    }
    locations.validate()?;
    Ok(locations)
}
fn advance(
    state: &mut State,
    batch: &crate::archive_git::Batch,
    updates: Vec<(String, TreeFile)>,
    message: &str,
) -> Result<(), String> {
    let mut files = state.files.clone();
    files.extend(updates);
    let tree = files
        .iter()
        .map(|(path, file)| (path.clone(), file.blob.clone()))
        .collect();
    let commit = batch.push(state.head.as_deref(), &tree, ARCHIVE_REF, message)?;
    state.head = Some(commit);
    state.files = files;
    Ok(())
}
pub fn publish(site: &Path) -> Result<Value, String> {
    if std::env::var("GITHUB_REPOSITORY").ok().as_deref() != Some(REPOSITORY)
        || std::env::var("GITHUB_REF").ok().as_deref() != Some("refs/heads/dev")
    {
        return Err("archive publication requires this repository's reviewed dev workflow".into());
    }
    let api = Api {
        client: Client::builder()
            .timeout(Duration::from_secs(180))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("pages-archive-publisher")
            .build()
            .map_err(|e| e.to_string())?,
        token: std::env::var("GH_TOKEN").map_err(|_| "archive publication token missing")?,
    };
    let mut state = load(&api)?;
    let (mut local, budget) = objects(site, true)?;
    if local.is_empty() {
        return Err("no verified archive objects to publish".into());
    }
    let (inputs, catalog, compressed) =
        public_inputs::prepare(site, &walk(site)?, &state.locations.public_inputs)?;
    for item in inputs
        .objects
        .values()
        .chain(inputs.atlas_evidence.iter().flat_map(|e| &e.parts))
        .chain(inputs.truth_export.iter().flat_map(|e| &e.parts))
    {
        let path = &item.artifact;
        if !local.contains_key(path) && site.join(path).exists() {
            let raw = archive_cache::read(site, path)?.ok_or("compressed public input missing")?;
            local.insert(
                path.clone(),
                Object {
                    path: path.clone(),
                    bytes: raw.len() as u64,
                    blob: git_blob(&raw),
                },
            );
        }
    }
    let missing = pending(&local, &state)?;
    let uploaded = missing.len();
    check_object_count(state.files.len() - usize::from(state.index_raw.is_some()) + uploaded)?;
    let mut at = 0;
    while at < missing.len() {
        let start = at;
        let mut bytes = 0;
        while at < missing.len()
            && at - start < 32
            && (at == start || bytes + missing[at].bytes <= BATCH_CAP)
        {
            bytes += missing[at].bytes;
            at += 1;
        }
        let git = crate::archive_git::Batch::new(
            &format!("https://github.com/{REPOSITORY}.git"),
            state.head.as_deref(),
            &api.token,
        )?;
        let mut files = vec![];
        for object in &missing[start..at] {
            let raw = archive_cache::read(site, &object.path)?.ok_or("archive disappeared")?;
            if raw.len() as u64 != object.bytes || git.write_blob(&raw)? != object.blob {
                return Err("archive changed during publication".into());
            }
            files.push((
                object.path.clone(),
                TreeFile {
                    blob: object.blob.clone(),
                    bytes: object.bytes,
                },
            ));
        }
        advance(
            &mut state,
            &git,
            files,
            "Append verified immutable Pages archive objects",
        )?;
        println!("Archive checkpoint: {at}/{uploaded} new objects durably referenced");
    }
    let head = state
        .head
        .as_ref()
        .ok_or("archive reference missing")?
        .clone();
    let mut locations = extend_locations(&state, &local, |path| {
        read_url(&public_client()?, &raw_url(&head, path)?, OBJECT_CAP, false)?
            .ok_or("archive object missing".into())
    })?;
    locations.public_inputs = catalog;
    let raw = locations.encode()?;
    let blob = git_blob(&raw);
    if state
        .files
        .get(INDEX_PATH)
        .is_none_or(|value| value.blob != blob)
    {
        let git = crate::archive_git::Batch::new(
            &format!("https://github.com/{REPOSITORY}.git"),
            state.head.as_deref(),
            &api.token,
        )?;
        let previous = state
            .index_raw
            .as_deref()
            .map(|raw| (state.files[INDEX_PATH].blob.as_str(), raw));
        if git.write_index(&raw, previous)? != blob {
            return Err("archive index Git digest mismatch".into());
        }
        advance(
            &mut state,
            &git,
            vec![(
                INDEX_PATH.into(),
                TreeFile {
                    blob,
                    bytes: raw.len() as u64,
                },
            )],
            "Index verified Pages archive locations",
        )?;
    }
    let path = site.join(MAP_PATH);
    if fs::read(&path).ok().as_deref() != Some(&raw) {
        public_inputs::replace(site, MAP_PATH, &raw)?;
    }
    public_inputs::replace(site, public_inputs::MAP_PATH, &inputs.encode()?)?;
    Ok(
        json!({"uploaded_objects":uploaded,"reused_objects":local.len()-uploaded,
        "archive_commit":state.head,"public_bytes":budget.content_bytes,"public_limit_bytes":PUBLIC_CAP,
        "history_copy_bytes":budget.history_copy_bytes,"public_upper_bound_bytes":budget.upper_bound(),
        "compressed_inputs_created":compressed,"public_input_paths":inputs.objects.len()}),
    )
}
pub fn stage(site: &Path, output: &Path) -> Result<Value, String> {
    for path in [
        "assets/public-input-fetch.js",
        "assets/public-input-fetch.mjs",
    ] {
        if !site.join(path).is_file() {
            return Err("public input browser adapter is unavailable".into());
        }
    }
    if output.exists() {
        return Err("public staging directory already exists".into());
    }
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let absolute = parent.canonicalize().map_err(|e| e.to_string())?.join(
        output
            .file_name()
            .ok_or("public staging filename missing")?,
    );
    if absolute.starts_with(site.canonicalize().map_err(|e| e.to_string())?) {
        return Err("public staging must be outside generated site".into());
    }
    let (objects, budget) = objects(site, true)?;
    let locations = decode_locations(&fs::read(site.join(MAP_PATH)).map_err(|e| e.to_string())?)?;
    let inputs = public_inputs::Inputs::decode(
        &fs::read(site.join(public_inputs::MAP_PATH)).map_err(|e| e.to_string())?,
    )?;
    for (path, size) in walk(site)? {
        if !public_inputs::candidate(&path, size) {
            continue;
        }
        if let Some(evidence) = inputs.multipart(&path) {
            if size != evidence.bytes
                || evidence.parts.iter().any(|part| {
                    !locations.objects.contains_key(&part.artifact)
                        || locations.public_inputs.get(&part.digest) != Some(part)
                })
            {
                return Err("unpublished Atlas evidence part".into());
            }
            evidence.verify(&fs::read(site.join(&path)).map_err(|e| e.to_string())?)?;
            continue;
        }
        let item = inputs
            .objects
            .get(&path)
            .ok_or("refusing to omit an unbound public JSON input")?;
        let raw = fs::read(site.join(&path)).map_err(|e| e.to_string())?;
        if public_inputs::digest(&raw) != item.digest
            || item.bytes != size
            || !locations.objects.contains_key(&item.artifact)
        {
            return Err("public JSON transport binding mismatch".into());
        }
    }
    for (path, object) in &objects {
        if !locations
            .objects
            .get(path)
            .is_some_and(|item| item.blob == object.blob && item.bytes == object.bytes)
        {
            return Err("refusing to omit an unpublished archive object".into());
        }
    }
    fs::create_dir(output).map_err(|e| e.to_string())?;
    let mut count = 0;
    let mut bytes = 0u64;
    for (path, size) in walk(site)? {
        if archive_cache::coordinate(&path).is_ok()
            || public_inputs::frozen(&path).is_some()
            || public_inputs::candidate(&path, size)
        {
            continue;
        }
        let target = output.join(&path);
        fs::create_dir_all(target.parent().unwrap()).map_err(|e| e.to_string())?;
        if path.ends_with(".html") {
            let raw = public_inputs::inject_html(
                &fs::read(site.join(&path)).map_err(|e| e.to_string())?,
                &path,
            )?;
            bytes += raw.len() as u64;
            fs::write(&target, raw).map_err(|e| e.to_string())?;
        } else if fs::hard_link(site.join(&path), &target).is_err() {
            fs::copy(site.join(&path), &target).map_err(|e| e.to_string())?;
            bytes += size;
        } else {
            bytes += size;
        }
        count += 1;
    }
    if budget.history_copy_bytes > 0 {
        // Copy the exact staged public bytes. Do not add this path to the
        // generated cache or the persistent archive on every publication.
        let raw = fs::read(output.join(RECEIPTS)).map_err(|e| e.to_string())?;
        let ledger = crate::release_inventory::parse_json(&raw).map_err(|e| e.to_string())?;
        let target = output.join(observation_read::history_path(&ledger)?);
        fs::create_dir(output.join(HISTORY_DIR)).map_err(|e| e.to_string())?;
        let copied = fs::copy(output.join(HISTORY), target).map_err(|e| e.to_string())?;
        if copied != budget.history_copy_bytes {
            return Err("public Library history changed during staging".into());
        }
        bytes += copied;
        count += 1;
    }
    if bytes > PUBLIC_CAP {
        return Err("staged public site exceeds official 1 GB limit".into());
    }
    Ok(
        json!({"public_files":count,"public_bytes":bytes,"history_copy_bytes":budget.history_copy_bytes,
        "external_archive_objects":objects.len(),"public_limit_bytes":PUBLIC_CAP}),
    )
}

/// Restore immutable observations into a new preview. Parse each full document
/// without sending gigabytes through a pipe or allocating every node a second
/// time before the browser loads it. Cache misses still use metered downloads.
pub fn preview_architecture(cache: &Path, site: &Path, input: impl Read) -> Result<Value, String> {
    #[derive(Deserialize)]
    struct Entry {
        path: String,
        digest: String,
        truth_release_digest: String,
        atlas_graph_digest: String,
    }
    #[derive(Deserialize)]
    struct Snapshot {
        schema_version: String,
        truth_release_digest: String,
        atlas_graph_digest: String,
    }
    let mut index = Vec::new();
    input
        .take(ARCHITECTURE_CAP + 1)
        .read_to_end(&mut index)
        .map_err(|e| e.to_string())?;
    if index.len() as u64 > ARCHITECTURE_CAP {
        return Err("preview history exceeds bound".into());
    }
    let entries: Vec<Entry> = serde_json::from_slice(&index).map_err(|e| e.to_string())?;
    let mut seen = BTreeSet::new();
    for entry in &entries {
        if !entry.path.starts_with("data/architecture/")
            || !entry.path.ends_with(".json")
            || entry.digest.strip_prefix("sha256:") != Some(archive_cache::coordinate(&entry.path)?)
            || ![&entry.truth_release_digest, &entry.atlas_graph_digest]
                .iter()
                .all(|d| d.strip_prefix("sha256:").is_some_and(|v| hex(v, 64)))
            || !seen.insert(&entry.path)
        {
            return Err("invalid preview architecture coordinate".into());
        }
    }
    // The caller has already staged the fresh indexes in site/data. Require a
    // private, previously absent history directory even when every entry misses.
    if cache.is_symlink() || site.is_symlink() || site.join("data").is_symlink() {
        return Err("preview history cannot follow symlinks".into());
    }
    fs::create_dir(site.join("data/architecture")).map_err(|e| e.to_string())?;
    let restore = |entry: &Entry| -> Result<bool, String> {
        let Some(raw) = archive_cache::read_bound(cache, &entry.path, &entry.digest)? else {
            return Ok(false);
        };
        if raw.len() as u64 > ARCHITECTURE_CAP {
            return Err("cached preview history exceeds bound".into());
        }
        let text = std::str::from_utf8(&raw).map_err(|e| e.to_string())?;
        let snapshot: Snapshot =
            serde_json::from_str(text).map_err(|e| format!("{}: {e}", entry.path))?;
        if !text.trim_start().starts_with('{')
            || snapshot.schema_version != "pages-architecture-snapshot.v1"
            || snapshot.truth_release_digest != entry.truth_release_digest
            || snapshot.atlas_graph_digest != entry.atlas_graph_digest
        {
            return Err(format!(
                "Architecture snapshot binding mismatch: {}",
                entry.path
            ));
        }
        public_inputs::replace(site, &entry.path, &raw)?;
        Ok(true)
    };
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(3)
        .min(entries.len());
    std::thread::scope(|scope| {
        let mut jobs = Vec::new();
        for offset in 0..workers {
            let entries = &entries;
            jobs.push(scope.spawn(move || -> Result<Vec<usize>, String> {
                let mut hits = Vec::new();
                for i in (offset..entries.len()).step_by(workers) {
                    if restore(&entries[i])? {
                        hits.push(i);
                    }
                }
                Ok(hits)
            }));
        }
        let mut hits = Vec::new();
        for job in jobs {
            hits.extend(
                job.join()
                    .map_err(|_| "preview history worker panicked")??,
            );
        }
        hits.sort_unstable();
        Ok(json!(hits))
    })
}

/// A generated cache can be ahead of the public deployment. In that case
/// the startup graph, layouts and shards all miss together. Pin one verified
/// locations map for these immutable objects, without refreshing it per shard.
pub fn preview_startup(site: &Path, input: impl Read) -> Result<Value, String> {
    #[derive(Deserialize)]
    struct Artifact {
        path: String,
        digest: String,
        bytes: u64,
    }
    #[derive(Deserialize)]
    struct Request {
        cache: Option<std::path::PathBuf>,
        remaining_bytes: u64,
        entries: Vec<Artifact>,
    }
    const INDEX_LIMIT: u64 = 1024 * 1024;
    const TRANSFER_LIMIT: u64 = 64 * 1024 * 1024;
    let mut raw = Vec::new();
    input
        .take(INDEX_LIMIT + 1)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    if raw.len() as u64 > INDEX_LIMIT {
        return Err("preview startup index exceeds bound".into());
    }
    let request: Request = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    if request.remaining_bytes > 384 * 1024 * 1024 || !(1..=68).contains(&request.entries.len()) {
        return Err("invalid preview startup budget or artifact count".into());
    }
    let mut entries = BTreeMap::new();
    for entry in &request.entries {
        if !entry.path.starts_with("data/atlas-startup/")
            || !entry.path.ends_with(".json.gz")
            || entry.digest.strip_prefix("sha256:") != Some(archive_cache::coordinate(&entry.path)?)
            || !(1..=OBJECT_CAP).contains(&entry.bytes)
            || entries
                .insert(&entry.path, entry)
                .is_some_and(|old| old.bytes != entry.bytes)
        {
            return Err("invalid preview startup coordinate".into());
        }
    }
    if site.is_symlink() || site.join("data").is_symlink() {
        return Err("preview startup cannot follow symlinks".into());
    }
    fs::create_dir(site.join("data/atlas-startup")).map_err(|e| e.to_string())?;
    let base = reqwest::Url::parse(PUBLIC_BASE).map_err(|e| e.to_string())?;
    let mut remote = None;
    let mut reused = 0;
    let mut network = 0;
    for (path, entry) in entries {
        let cached = request
            .cache
            .as_ref()
            .map(|root| archive_cache::read_bound(root, path, &entry.digest))
            .transpose()?
            .flatten();
        let bytes = if let Some(bytes) = cached {
            reused += 1;
            bytes
        } else {
            let mut meter = Transfer::new(TRANSFER_LIMIT.min(request.remaining_bytes - network));
            let (client, map) = match &remote {
                Some(source) => source,
                None => {
                    let client = public_client()?;
                    let map = fetch_locations(&client, &base, &mut meter)
                        .map_err(|e| format!("{MAP_PATH}: {e}"))?;
                    remote.insert((client, map))
                }
            };
            let bytes = fetch_immutable(client, &base, map.as_ref(), path, &mut meter)
                .map_err(|e| format!("{path}: {e}"))?;
            network += meter.bytes;
            bytes
        };
        if bytes.len() as u64 != entry.bytes {
            return Err(format!("preview startup size mismatch: {path}"));
        }
        public_inputs::replace(site, path, &bytes)?;
    }
    Ok(json!({"reused_verified_objects":reused,"network_bytes":network}))
}

pub fn preview_transport(site: &Path) -> Result<Value, String> {
    let inventory = walk(site)?;
    let (inputs, _, compressed) = public_inputs::prepare(site, &inventory, &BTreeMap::new())?;
    public_inputs::replace(site, public_inputs::MAP_PATH, &inputs.encode()?)?;
    for (path, _) in inventory {
        if path.ends_with(".html") {
            let raw = fs::read(site.join(&path)).map_err(|e| e.to_string())?;
            fs::write(site.join(&path), public_inputs::inject_html(&raw, &path)?)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(
        json!({"preview_transport_paths":inputs.objects.len(),"compressed_inputs_created":compressed,"deployment":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    #[test]
    fn http_gzip_preserves_the_original_artifact_compression_and_bounds_both_layers() {
        fn gzip(raw: &[u8]) -> Vec<u8> {
            use std::io::Write;
            let mut encoder = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
            encoder.write_all(raw).unwrap();
            encoder.finish().unwrap()
        }
        let raw = [b"{\"graph\":\"".as_slice(), &vec![b'x'; 10000], b"\"}\n"].concat();
        let transport = gzip(&raw);
        assert!(transport.len() < raw.len());
        assert_eq!(
            decode_transport(transport.clone(), "gzip", 20000).unwrap(),
            raw
        );
        let artifact = gzip(&raw);
        assert_eq!(
            decode_transport(gzip(&artifact), "gzip", 20000).unwrap(),
            artifact
        );
        assert!(decode_transport(transport, "gzip", 1000).is_err());
        assert!(decode_transport(vec![0; 1001], "identity", 1000).is_err());
        assert!(decode_transport(vec![], "br", 1000).is_err());
    }
    struct Temporary(PathBuf);
    impl Temporary {
        fn new() -> Self {
            static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "pages-archive-stage-{}-{}-{}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap(),
                SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for Temporary {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn preview_wire_budget_counts_retries_and_bounds_the_compressed_layer() {
        let mut meter = Transfer::new(9);
        struct Disconnect;
        impl Read for Disconnect {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("test disconnect"))
            }
        }
        let interrupted = b"abc".as_slice().chain(Disconnect);
        assert!(matches!(
            meter.read(interrupted, 10),
            Err(ReadError::Transient(_))
        ));
        assert_eq!(meter.bytes, 3);
        assert_eq!(meter.read(b"123456".as_slice(), 10).unwrap(), b"123456");
        assert_eq!(meter.bytes, meter.limit);
        let mut meter = Transfer::new(2);
        assert!(matches!(
            meter.read(b"123456".as_slice(), 10),
            Err(ReadError::Permanent(_))
        ));
        assert_eq!(meter.bytes, 3);
        let mut meter = Transfer::new(10);
        let raw = meter.read(b"123456".as_slice(), 3).unwrap();
        assert!(decode_transport(raw, "identity", 3).is_err());
        assert_eq!(meter.bytes, 4);
    }

    #[test]
    fn immutable_fetch_never_falls_back_from_an_incomplete_published_map() {
        let mut locations = Locations::empty();
        locations.objects.insert(
            format!("data/atlas-startup/{}.json.gz", "d".repeat(64)),
            Location {
                commit: "a".repeat(40),
                blob: "b".repeat(40),
                digest: format!("sha256:{}", "d".repeat(64)),
                bytes: 8,
            },
        );
        locations.validate().unwrap();
        let base = reqwest::Url::parse(PUBLIC_BASE).unwrap();
        let mut meter = Transfer::new(0);
        let err = fetch_immutable(
            &public_client().unwrap(),
            &base,
            Some(&locations),
            &format!("data/atlas-startup/{}.json.gz", "e".repeat(64)),
            &mut meter,
        )
        .unwrap_err();
        assert_eq!(err, "published archive location missing");
        assert_eq!(meter.bytes, 0);
    }

    fn preview_fixture(cache: &Path, bytes: &[u8]) -> Value {
        let digest = public_inputs::digest(bytes);
        let path = format!("data/architecture/{}.json", &digest[7..]);
        public_inputs::replace(cache, &path, bytes).unwrap();
        json!({"path":path,"digest":digest,
            "truth_release_digest":public_inputs::digest(b"release"),
            "atlas_graph_digest":public_inputs::digest(b"graph")})
    }

    #[test]
    fn preview_architecture_rejects_crossed_bindings_and_malformed_documents() {
        let cache = Temporary::new();
        let snapshot = json!({"schema_version":"pages-architecture-snapshot.v1",
            "truth_release_digest":public_inputs::digest(b"release"),
            "atlas_graph_digest":public_inputs::digest(b"graph"), "nodes":[]});
        let mut broken = vec![];
        for field in [
            "schema_version",
            "truth_release_digest",
            "atlas_graph_digest",
        ] {
            let mut wrong = snapshot.clone();
            wrong[field] = public_inputs::digest(b"foreign").into();
            broken.push(serde_json::to_vec(&wrong).unwrap());
        }
        let raw = serde_json::to_vec(&snapshot).unwrap();
        for tail in [
            b",\"nested\":[1,]}".as_slice(),
            b",\"note\":\"\xff\"}",
            b"}{}",
        ] {
            broken.push([&raw[..raw.len() - 1], tail].concat());
        }
        broken.push(
            serde_json::to_vec(&json!([
                snapshot["schema_version"],
                snapshot["truth_release_digest"],
                snapshot["atlas_graph_digest"]
            ]))
            .unwrap(),
        );
        for bytes in broken {
            // The digest is correct even for corrupt documents.
            let entry = preview_fixture(&cache.0, &bytes);
            let site = Temporary::new();
            fs::create_dir(site.0.join("data")).unwrap();
            let index = json!([entry]).to_string();
            assert!(preview_architecture(&cache.0, &site.0, index.as_bytes()).is_err());
            assert!(!site.0.join(entry["path"].as_str().unwrap()).exists());
        }
    }

    #[test]
    fn preview_architecture_requires_distinct_exact_json_coordinates_before_restoring() {
        let cache = Temporary::new();
        let entry = preview_fixture(&cache.0, b"{}");
        let path = entry["path"].as_str().unwrap();
        let mut invalid = vec![json!([entry, entry])];
        for other in [
            format!("{path}.gz"),
            path.replace("architecture", "library"),
            path.replace("architecture", "../architecture"),
            format!("data/architecture/{}.json", "b".repeat(64)),
        ] {
            let mut bad = entry.clone();
            bad["path"] = other.into();
            invalid.push(json!([bad]));
        }
        for field in ["digest", "truth_release_digest", "atlas_graph_digest"] {
            let mut bad = entry.clone();
            bad[field] = "sha256:invalid".into();
            invalid.push(json!([bad]));
        }
        let site = Temporary::new();
        fs::create_dir(site.0.join("data")).unwrap();
        for index in invalid {
            assert!(preview_architecture(&cache.0, &site.0, index.to_string().as_bytes()).is_err());
            assert!(!site.0.join("data/architecture").exists());
        }
    }

    #[test]
    #[cfg(unix)]
    fn preview_architecture_rejects_links_in_cache_and_output() {
        use std::os::unix::fs::symlink;
        let cache = Temporary::new();
        let foreign = Temporary::new();
        let entry = preview_fixture(&foreign.0, b"{}");
        let index = json!([entry]).to_string();
        for link in ["data", "data/architecture"] {
            let site = Temporary::new();
            let target = site.0.join(link);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            symlink(&foreign.0, target).unwrap();
            assert!(preview_architecture(&cache.0, &site.0, index.as_bytes()).is_err());
        }
        let site = Temporary::new();
        fs::create_dir(site.0.join("data")).unwrap();
        symlink(foreign.0.join("data"), cache.0.join("data")).unwrap();
        assert!(
            preview_architecture(&cache.0, &site.0, index.as_bytes())
                .unwrap_err()
                .contains("symlink")
        );
    }

    fn fixture(root: &Path, raw: &[u8]) -> Object {
        let path = format!("data/library/{:x}.json", Sha256::digest(raw));
        fs::create_dir_all(root.join("data/library")).unwrap();
        fs::write(root.join(&path), raw).unwrap();
        Object {
            path,
            blob: git_blob(raw),
            bytes: raw.len() as u64,
        }
    }
    fn state(local: &BTreeMap<String, Object>, commit: char) -> State {
        State {
            head: Some(commit.to_string().repeat(40)),
            files: local
                .iter()
                .map(|(path, o)| {
                    (
                        path.clone(),
                        TreeFile {
                            blob: o.blob.clone(),
                            bytes: o.bytes,
                        },
                    )
                })
                .collect(),
            locations: Locations::empty(),
            index_raw: None,
        }
    }
    #[test]
    fn only_missing_objects_are_planned_and_old_raw_urls_remain_immutable() {
        let temp = Temporary::new();
        let old = fixture(&temp.0, b"{\"old\":true}\n");
        let mut local = BTreeMap::from([(old.path.clone(), old.clone())]);
        let mut saved = state(&local, 'a');
        saved.locations = extend_locations(&saved, &local, |_| {
            panic!("local bytes are already verified")
        })
        .unwrap();
        let newer = fixture(&temp.0, b"{\"new\":true}\n");
        local.insert(newer.path.clone(), newer.clone());
        let todo = pending(&local, &saved).unwrap();
        assert_eq!(todo.len(), 1);
        assert_eq!(todo[0].path, newer.path);
        saved.head = Some("b".repeat(40));
        saved.files.insert(
            newer.path.clone(),
            TreeFile {
                blob: newer.blob,
                bytes: newer.bytes,
            },
        );
        let locations =
            extend_locations(&saved, &local, |_| panic!("no download required")).unwrap();
        assert_eq!(locations.objects[&old.path].commit, "a".repeat(40));
        assert_eq!(locations.objects[&newer.path].commit, "b".repeat(40));
        assert!(pending(&local, &saved).unwrap().is_empty());
        saved.files.get_mut(&old.path).unwrap().blob = "f".repeat(40);
        assert!(pending(&local, &saved).is_err());
    }
    #[test]
    fn archive_walk_uses_only_pinned_directories_and_requires_complete_trees() {
        let root = "a".repeat(40);
        let data = "b".repeat(40);
        let library = "c".repeat(40);
        let blob = "d".repeat(40);
        let name = format!("{}.json.gz", "f".repeat(64));
        let trees = BTreeMap::from([
            (
                root.clone(),
                json!({"sha":root, "truncated":false, "tree":[
                    {"type":"tree", "mode":"040000", "path":"data", "sha":data},
                    {"type":"blob", "mode":"100644", "path":INDEX_PATH, "sha":blob, "size":350}
                ]}),
            ),
            (
                data.clone(),
                json!({"sha":data, "truncated":false, "tree":[
                    {"type":"tree", "mode":"040000", "path":"library", "sha":library}
                ]}),
            ),
            (
                library.clone(),
                json!({"sha":library, "truncated":false, "tree":[
                    {"type":"blob", "mode":"100644", "path":name, "sha":blob, "size":77}
                ]}),
            ),
        ]);
        let read =
            |trees: &BTreeMap<String, Value>| tree_files(root.clone(), |id| Ok(trees[id].clone()));
        let files = read(&trees).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[INDEX_PATH].bytes, 350);
        let entry = &files[&format!("data/library/{name}")];
        assert_eq!(entry.blob, blob);
        assert_eq!(entry.bytes, 77);
        for (id, pointer, invalid) in [
            (&root, "/truncated", json!(true)),
            (&data, "/truncated", Value::Null),
            (&library, "/truncated", json!(true)),
            (&library, "/sha", json!(data)),
            (&data, "/tree/0/path", json!("foreign")),
            (&root, "/tree/0/path", json!("data/library")),
            (&library, "/tree/0/mode", json!("120000")),
            (&library, "/tree/0/sha", json!("bad")),
            (&library, "/tree/0/size", json!(OBJECT_CAP + 1)),
        ] {
            let mut bad = trees.clone();
            *bad.get_mut(id).unwrap().pointer_mut(pointer).unwrap() = invalid;
            assert!(read(&bad).is_err(), "{id} {pointer}");
        }
        for id in [&root, &library] {
            let mut bad = trees.clone();
            let entries = bad.get_mut(id).unwrap()["tree"].as_array_mut().unwrap();
            entries.push(entries[0].clone());
            assert!(read(&bad).is_err());
        }
    }

    #[test]
    fn archive_index_fits_the_queue_and_the_full_catalog_at_the_object_limit() {
        // On Dec 28, 14,081 objects already existed. Another 118 queued
        // releases at 89 new objects each would bring the total to 24,583.
        let projected_count = 14_081 + 118 * 89;
        check_object_count(projected_count).unwrap();
        let mut locations = Locations::empty();
        for n in 0..ARCHIVE_OBJECT_CAP {
            let digest = format!("{n:064x}");
            let path = format!("data/public-inputs/{digest}.json.gz");
            if n < CATALOG_CAP {
                let original = format!("sha256:{:064x}", n + ARCHIVE_OBJECT_CAP);
                locations.public_inputs.insert(
                    original.clone(),
                    public_inputs::Payload {
                        digest: original,
                        bytes: public_inputs::DECODED_CAP,
                        artifact: path.clone(),
                    },
                );
            }
            locations.objects.insert(
                path,
                Location {
                    commit: "a".repeat(40),
                    blob: "b".repeat(40),
                    digest: format!("sha256:{digest}"),
                    bytes: OBJECT_CAP,
                },
            );
        }
        let raw = locations.encode().unwrap();
        assert!(raw.len() > 8 * 1024 * 1024);
        let decoded = decode_locations(&raw).unwrap();
        assert_eq!(decoded.objects, locations.objects);
        assert_eq!(decoded.public_inputs, locations.public_inputs);
        assert!(check_object_count(ARCHIVE_OBJECT_CAP + 1).is_err());
        assert!(
            decode_locations(&vec![b' '; MAP_CAP as usize + 1])
                .unwrap_err()
                .contains("exceed bound")
        );
    }

    #[test]
    fn public_staging_keeps_all_source_bytes_in_the_cache_and_omits_only_published_objects() {
        let temp = Temporary::new();
        let site = temp.0.join("site");
        fs::create_dir(&site).unwrap();
        fs::create_dir_all(site.join("assets")).unwrap();
        fs::write(
            site.join("assets/public-input-fetch.js"),
            b"browser adapter",
        )
        .unwrap();
        fs::write(
            site.join("assets/public-input-fetch.mjs"),
            b"browser adapter",
        )
        .unwrap();
        let object = fixture(&site, b"{\"snapshot\":1}\n");
        let card = b"<details data-result-row><summary>Original result</summary></details>";
        let card_path = format!(
            "assets/result-cards/{}.html",
            &public_inputs::digest(card)[7..]
        );
        fs::create_dir_all(site.join("assets/result-cards")).unwrap();
        fs::write(site.join(&card_path), card).unwrap();
        fs::write(
            site.join("index.html"),
            b"<html><head></head><body>public page</body></html>",
        )
        .unwrap();
        fs::write(
            site.join(public_inputs::MAP_PATH),
            public_inputs::Inputs::empty().encode().unwrap(),
        )
        .unwrap();
        let local = BTreeMap::from([(object.path.clone(), object.clone())]);
        let saved = state(&local, 'a');
        let locations = extend_locations(&saved, &local, |_| panic!()).unwrap();
        fs::write(site.join(MAP_PATH), locations.encode().unwrap()).unwrap();
        let public = temp.0.join("public");
        let report = stage(&site, &public).unwrap();
        assert_eq!(fs::read(public.join(&card_path)).unwrap(), card);
        assert_eq!(report["external_archive_objects"], 1);
        assert!(
            fs::read_to_string(public.join("index.html"))
                .unwrap()
                .contains("public-input-fetch.js")
        );
        assert_eq!(
            fs::read(site.join("index.html")).unwrap(),
            b"<html><head></head><body>public page</body></html>"
        );
        assert_eq!(
            fs::read(site.join(&object.path)).unwrap(),
            b"{\"snapshot\":1}\n"
        );
        assert!(!public.join(&object.path).exists());
        assert_eq!(
            fs::read(public.join(MAP_PATH)).unwrap(),
            locations.encode().unwrap()
        );
        fs::write(site.join(MAP_PATH), Locations::empty().encode().unwrap()).unwrap();
        let incomplete = temp.0.join("incomplete");
        assert!(stage(&site, &incomplete).is_err());
        assert!(!incomplete.exists());
    }
    #[test]
    fn public_staging_preserves_original_graphs_and_routes_only_verified_compressed_bytes() {
        let temp = Temporary::new();
        let site = temp.0.join("site");
        fs::create_dir_all(site.join("assets")).unwrap();
        fs::create_dir_all(site.join("data")).unwrap();
        for path in [
            "public-input-fetch.js",
            "public-input-fetch.mjs",
            "library-version.js",
        ] {
            fs::write(site.join("assets").join(path), b"browser adapter").unwrap();
        }
        fs::write(
            site.join("library-version.html"),
            b"<head>version reader</head>",
        )
        .unwrap();
        fs::write(
            site.join("404.html"),
            b"<head>archivedRoute library-version.html</head>",
        )
        .unwrap();
        let release = "a".repeat(64);
        fs::write(site.join("data/library-history.v1.json"), serde_json::to_vec(&json!({
            "schema_version":"pages-library-history.v1","entries":[{"truth_release_digest":format!("sha256:{release}")}]
        })).unwrap()).unwrap();
        let frozen = format!("release/{release}/node/{}/index.html", "b".repeat(64));
        fs::create_dir_all(site.join(&frozen).parent().unwrap()).unwrap();
        fs::write(site.join(&frozen), b"<head>original frozen page</head>").unwrap();
        let raw = [
            b"{\"graph\":\"".as_slice(),
            &vec![b'x'; 1024 * 1024],
            b"\"}\n",
        ]
        .concat();
        fs::write(site.join("data/truth-graph.v1.json"), &raw).unwrap();
        let (inputs, catalog, _) =
            public_inputs::prepare(&site, &walk(&site).unwrap(), &BTreeMap::new()).unwrap();
        let (local, _) = objects(&site, true).unwrap();
        let state = state(&local, 'a');
        let mut locations = extend_locations(&state, &local, |_| panic!()).unwrap();
        locations.public_inputs = catalog;
        fs::write(site.join(MAP_PATH), locations.encode().unwrap()).unwrap();
        fs::write(site.join(public_inputs::MAP_PATH), inputs.encode().unwrap()).unwrap();
        let output = temp.0.join("public");
        stage(&site, &output).unwrap();
        assert!(!output.join("data/truth-graph.v1.json").exists());
        assert!(!output.join(&frozen).exists());
        assert!(output.join("library-version.html").is_file());
        assert_eq!(
            fs::read(site.join("data/truth-graph.v1.json")).unwrap(),
            raw
        );
        assert_eq!(
            fs::read(site.join(&frozen)).unwrap(),
            b"<head>original frozen page</head>"
        );
        fs::write(site.join("data/truth-graph.v1.json"), vec![b'y'; raw.len()]).unwrap();
        assert!(
            stage(&site, &temp.0.join("corrupt")).is_err(),
            "a mismatched original must never be omitted"
        );
    }
    #[test]
    fn public_history_copy_is_staged_once_and_charged_only_when_it_fits() {
        let temp = Temporary::new();
        let site = temp.0.join("site");
        fs::create_dir_all(site.join("assets")).unwrap();
        fs::create_dir_all(site.join("data")).unwrap();
        for name in ["public-input-fetch.js", "public-input-fetch.mjs"] {
            fs::write(site.join("assets").join(name), b"adapter").unwrap();
        }
        fs::write(site.join(MAP_PATH), Locations::empty().encode().unwrap()).unwrap();
        fs::write(
            site.join(public_inputs::MAP_PATH),
            public_inputs::Inputs::empty().encode().unwrap(),
        )
        .unwrap();
        let ledger = json!({"schema_version":"pages-ingestion-receipts.v1",
            "entries":[{"release_digest":"a","library_entry_digest":"x","deployed":true}]});
        let history =
            br#"{"schema_version":"pages-library-history.v1","current_truth_release_digest":"a",
            "entries":[{"truth_release_digest":"a","digest":"x"}]}"#;
        fs::write(
            site.join(RECEIPTS),
            serde_json::to_vec_pretty(&ledger).unwrap(),
        )
        .unwrap();
        fs::write(site.join(HISTORY), history).unwrap();
        let alias = observation_read::history_path(&ledger).unwrap();
        let before = plan(&site).unwrap();
        let copy_bytes = history.len() as u64;
        assert_eq!(before["history_copy_bytes"], copy_bytes);
        let public = temp.0.join("public");
        let staged = stage(&site, &public).unwrap();
        assert_eq!(staged["history_copy_bytes"], copy_bytes);
        assert_eq!(fs::read(public.join(&alias)).unwrap(), history);
        assert_eq!(fs::read(public.join(HISTORY)).unwrap(), history);
        assert!(!site.join(HISTORY_DIR).exists());
        assert_eq!(plan(&site).unwrap(), before);
        let files = walk(&public).unwrap();
        assert_eq!(staged["public_files"], files.len());
        assert_eq!(
            staged["public_bytes"],
            files.iter().map(|(_, n)| n).sum::<u64>()
        );
        let filler = fs::File::create(site.join("content.bin")).unwrap();
        let remaining = PUBLIC_CAP - before["public_upper_bound_bytes"].as_u64().unwrap();
        filler.set_len(remaining).unwrap();
        assert_eq!(plan(&site).unwrap()["public_upper_bound_bytes"], PUBLIC_CAP);
        filler.set_len(remaining + 1).unwrap();
        assert_eq!(plan(&site).unwrap()["history_copy_bytes"], 0);
        let full = temp.0.join("full");
        stage(&site, &full).unwrap();
        assert!(!full.join(&alias).exists());
        assert_eq!(fs::read(full.join(HISTORY)).unwrap(), history);
        filler.set_len(remaining + copy_bytes + 1).unwrap();
        assert!(plan(&site).unwrap_err().contains("exceeds 1 GB"));
        filler.set_len(0).unwrap();
        fs::create_dir(site.join(HISTORY_DIR)).unwrap();
        fs::write(site.join(&alias), b"stale").unwrap();
        assert!(plan(&site).unwrap_err().contains("reserved"));
    }

    #[test]
    fn staging_counts_published_maps_once_at_production_size() {
        // The Dec 28 deployment passed publication but failed staging when the
        // newly written maps were charged on top of the same planning reserve.
        let temp = Temporary::new();
        let site = temp.0.join("site");
        fs::create_dir_all(site.join("assets")).unwrap();
        fs::create_dir_all(site.join("data")).unwrap();
        let adapter = b"adapter";
        for name in ["public-input-fetch.js", "public-input-fetch.mjs"] {
            fs::write(site.join("assets").join(name), adapter).unwrap();
        }
        let html = b"<html><head></head><body>public</body></html>";
        fs::write(site.join("index.html"), html).unwrap();
        let base = 970_039_840;
        fs::File::create(site.join("content.bin"))
            .unwrap()
            .set_len(base - html.len() as u64 - 2 * adapter.len() as u64)
            .unwrap();
        let before = plan(&site).unwrap();
        assert_eq!(before["public_bytes"], base);
        for (path, mut raw, bytes) in [
            (MAP_PATH, Locations::empty().encode().unwrap(), 4_978_355),
            (
                public_inputs::MAP_PATH,
                public_inputs::Inputs::empty().encode().unwrap(),
                8_425,
            ),
        ] {
            raw.resize(bytes, b' ');
            fs::write(site.join(path), raw).unwrap();
        }
        let output = temp.0.join("public");
        let staged = stage(&site, &output).unwrap();
        let added = public_inputs::inject_html(html, "index.html")
            .unwrap()
            .len()
            - html.len();
        assert_eq!(staged["public_bytes"], 975_026_620 + added);
        assert_eq!(
            staged["public_bytes"],
            walk(&output)
                .unwrap()
                .iter()
                .map(|(_, size)| size)
                .sum::<u64>()
        );
        assert_eq!(plan(&site).unwrap(), before);
    }

    #[test]
    fn preflight_includes_both_map_caps_and_each_depth_specific_tag_at_the_limit() {
        let temp = Temporary::new();
        let mut reserved = MAP_CAP + public_inputs::MAP_CAP;
        for path in ["index.html", "knowledge/node/example/index.html"] {
            let html = b"<head></head>";
            fs::create_dir_all(temp.0.join(path).parent().unwrap()).unwrap();
            fs::write(temp.0.join(path), html).unwrap();
            reserved += public_inputs::inject_html(html, path).unwrap().len() as u64;
        }
        let file = fs::File::create(temp.0.join("content.bin")).unwrap();
        file.set_len(PUBLIC_CAP - reserved).unwrap();
        assert_eq!(
            plan(&temp.0).unwrap()["public_upper_bound_bytes"],
            PUBLIC_CAP
        );
        file.set_len(PUBLIC_CAP - reserved + 1).unwrap();
        let error = plan(&temp.0).unwrap_err();
        assert!(error.contains("upper bound exceeds 1 GB"));
        assert!(error.contains("\"public_upper_bound_bytes\":1000000001"));
    }

    #[test]
    fn the_official_site_budget_is_checked_before_any_archive_publication() {
        let temp = Temporary::new();
        let file = fs::File::create(temp.0.join("too-big.bin")).unwrap();
        file.set_len(PUBLIC_CAP + 1).unwrap();
        assert!(plan(&temp.0).unwrap_err().contains("exceeds 1 GB"));
    }
    #[test]
    fn maps_cannot_redirect_credentials_or_replace_original_content_coordinates() {
        let temp = Temporary::new();
        let object = fixture(&temp.0, b"immutable");
        let local = BTreeMap::from([(object.path.clone(), object)]);
        let saved = state(&local, 'a');
        let map = extend_locations(&saved, &local, |_| panic!()).unwrap();
        let mut value = serde_json::to_value(&map).unwrap();
        value["repository"] = json!("foreign/repository");
        assert!(decode_locations(&serde_json::to_vec(&value).unwrap()).is_err());
        let path = local.keys().next().unwrap();
        value = serde_json::to_value(&map).unwrap();
        value["objects"][path]["digest"] = json!(format!("sha256:{}", "f".repeat(64)));
        assert!(decode_locations(&serde_json::to_vec(&value).unwrap()).is_err());
        assert!(raw_url(&"a".repeat(40), "../../private").is_err());
        assert!(raw_url("https://foreign.test/", path).is_err());
    }
}
