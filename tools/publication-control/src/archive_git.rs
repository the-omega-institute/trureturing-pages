//! Bounded Git transport. Each temporary partial clone holds one new batch.
use crate::archive_store::git_blob;
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compression, write::ZlibEncoder};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub struct Batch {
    directory: PathBuf,
    token: String,
}
impl Drop for Batch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}
fn drain(mut source: impl Read) -> Vec<u8> {
    let mut out = vec![];
    let mut chunk = [0; 8192];
    while let Ok(count) = source.read(&mut chunk) {
        if count == 0 {
            break;
        }
        let keep = count.min(65536usize.saturating_sub(out.len()));
        out.extend_from_slice(&chunk[..keep]);
    }
    out
}
fn terminate(child: &mut std::process::Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
    }
    let _ = child.wait();
}
impl Batch {
    pub fn new(remote: &str, head: Option<&str>, token: &str) -> Result<Self, String> {
        let directory = std::env::temp_dir().join(format!(
            "pages-archive-batch-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::create_dir(&directory).map_err(|e| e.to_string())?;
        let value = Self {
            directory,
            token: token.into(),
        };
        value.run(&["init", "--bare", "--quiet"], None)?;
        value.run(&["remote", "add", "origin", remote], None)?;
        value.run(&["config", "remote.origin.promisor", "true"], None)?;
        value.run(
            &["config", "remote.origin.partialclonefilter", "blob:none"],
            None,
        )?;
        if let Some(head) = head {
            value.run(
                &[
                    "fetch",
                    "--quiet",
                    "--filter=blob:none",
                    "--depth=1",
                    "origin",
                    head,
                ],
                None,
            )?;
        }
        Ok(value)
    }
    fn run(&self, args: &[&str], input: Option<&[u8]>) -> Result<String, String> {
        let authorization = format!(
            "AUTHORIZATION: basic {}",
            STANDARD.encode(format!("x-access-token:{}", self.token))
        );
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(&self.directory)
            .args(args)
            .env("GIT_CONFIG_COUNT", "5")
            .env("GIT_CONFIG_KEY_0", "http.https://github.com/.extraheader")
            .env("GIT_CONFIG_VALUE_0", "")
            .env("GIT_CONFIG_KEY_1", "http.https://github.com/.extraheader")
            .env("GIT_CONFIG_VALUE_1", &authorization)
            .env("GIT_CONFIG_KEY_2", "protocol.version")
            .env("GIT_CONFIG_VALUE_2", "2")
            .env("GIT_CONFIG_KEY_3", "http.lowSpeedLimit")
            .env("GIT_CONFIG_VALUE_3", "1024")
            .env("GIT_CONFIG_KEY_4", "http.lowSpeedTime")
            .env("GIT_CONFIG_VALUE_4", "120")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_AUTHOR_NAME", "github-actions[bot]")
            .env(
                "GIT_AUTHOR_EMAIL",
                "41898282+github-actions[bot]@users.noreply.github.com",
            )
            .env("GIT_COMMITTER_NAME", "github-actions[bot]")
            .env(
                "GIT_COMMITTER_EMAIL",
                "41898282+github-actions[bot]@users.noreply.github.com",
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in [
            "GIT_TRACE",
            "GIT_TRACE_CURL",
            "GIT_CURL_VERBOSE",
            "GIT_TRACE_PACKET",
            "GIT_TRACE2",
            "GIT_TRACE2_EVENT",
        ] {
            command.env_remove(name);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command
            .spawn()
            .map_err(|_| "archive Git executable unavailable")?;
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let out = std::thread::spawn(move || drain(stdout));
        let err = std::thread::spawn(move || drain(stderr));
        if let Some(raw) = input {
            if child.stdin.take().unwrap().write_all(raw).is_err() {
                terminate(&mut child);
                let _ = out.join();
                let _ = err.join();
                return Err("archive Git input failed".into());
            }
        } else {
            drop(child.stdin.take());
        }
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(_) => {
                    terminate(&mut child);
                    let _ = out.join();
                    let _ = err.join();
                    return Err("archive Git process wait failed".into());
                }
            }
            if started.elapsed() > Duration::from_secs(300) {
                terminate(&mut child);
                let _ = out.join();
                let _ = err.join();
                return Err(format!("archive Git {} timed out", args[0]));
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let raw = out.join().map_err(|_| "archive Git output reader failed")?;
        let error = err.join().map_err(|_| "archive Git error reader failed")?;
        if !status.success() {
            let clean = String::from_utf8_lossy(&error)
                .replace(&self.token, "[redacted]")
                .replace(&authorization, "[redacted]")
                .replace(
                    &STANDARD.encode(format!("x-access-token:{}", self.token)),
                    "[redacted]",
                );
            return Err(format!(
                "archive Git {} failed: {}",
                args[0],
                clean.chars().take(2048).collect::<String>()
            ));
        }
        String::from_utf8(raw).map_err(|_| "invalid archive Git output".into())
    }
    pub fn write_blob(&self, raw: &[u8]) -> Result<String, String> {
        let sha = git_blob(raw);
        let folder = self.directory.join("objects").join(&sha[..2]);
        fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let final_path = folder.join(&sha[2..]);
        if !final_path.exists() {
            let temporary = folder.join(format!("{}.tmp", &sha[2..]));
            let file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .map_err(|e| e.to_string())?;
            let mut encoder = ZlibEncoder::new(file, Compression::fast());
            encoder
                .write_all(format!("blob {}\0", raw.len()).as_bytes())
                .map_err(|e| e.to_string())?;
            encoder.write_all(raw).map_err(|e| e.to_string())?;
            encoder.finish().map_err(|e| e.to_string())?;
            fs::rename(temporary, final_path).map_err(|e| e.to_string())?;
        }
        Ok(sha)
    }
    pub fn write_index(
        &self,
        raw: &[u8],
        previous: Option<(&str, &[u8])>,
    ) -> Result<String, String> {
        if raw.len() as u64 > crate::archive_store::MAP_CAP {
            return Err("archive index exceeds bound".into());
        }
        if let Some((expected, previous)) = previous {
            if previous.len() as u64 > crate::archive_store::MAP_CAP
                || git_blob(previous) != expected
            {
                return Err("previous archive index failed verification".into());
            }
            // Git can use the replaced root index as a thin-pack delta base.
            // Reuse its already verified bytes; keep history blobs unfetched.
            self.write_blob(previous)?;
        }
        self.write_blob(raw)
    }
    fn tree(&self, entries: &[(String, &str, String)]) -> Result<String, String> {
        let mut raw = vec![];
        for (name, kind, sha) in entries {
            raw.extend_from_slice(
                format!(
                    "{} {kind} {sha}\t{name}\0",
                    if *kind == "tree" { "040000" } else { "100644" }
                )
                .as_bytes(),
            );
        }
        let result = self.run(&["mktree", "-z", "--missing"], Some(&raw))?;
        let sha = result.trim();
        if sha.len() != 40 || !sha.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("invalid archive Git tree receipt".into());
        }
        Ok(sha.into())
    }
    pub fn push(
        &self,
        head: Option<&str>,
        files: &BTreeMap<String, String>,
        reference: &str,
        message: &str,
    ) -> Result<String, String> {
        let mut data = vec![];
        for folder in crate::archive_cache::DIRECTORIES {
            let prefix = format!("data/{folder}/");
            let entries: Vec<_> = files
                .iter()
                .filter_map(|(path, sha)| {
                    path.strip_prefix(&prefix)
                        .map(|name| (name.to_string(), "blob", sha.clone()))
                })
                .collect();
            if !entries.is_empty() {
                data.push((folder.into(), "tree", self.tree(&entries)?));
            }
        }
        let mut root = vec![("data".into(), "tree", self.tree(&data)?)];
        if let Some(index) = files.get("archive-index.v1.json") {
            root.push(("archive-index.v1.json".into(), "blob", index.clone()));
        }
        let tree = self.tree(&root)?;
        let mut args = vec!["commit-tree", tree.as_str()];
        if let Some(head) = head {
            args.extend(["-p", head]);
        }
        let commit = self
            .run(&args, Some(message.as_bytes()))?
            .trim()
            .to_string();
        if commit.len() != 40 || !commit.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("invalid archive Git commit receipt".into());
        }
        self.run(
            &[
                "push",
                "--quiet",
                "origin",
                &format!("{commit}:refs/{reference}"),
            ],
            None,
        )?;
        Ok(commit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_git_batches_preserve_old_bytes_without_fetching_old_blobs_or_forcing_a_reference() {
        let origin = std::env::temp_dir().join(format!(
            "pages-archive-origin-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir(&origin).unwrap();
        let cleanup = Batch {
            directory: origin.clone(),
            token: "test-token".into(),
        };
        assert!(
            Command::new("git")
                .args(["init", "--bare", "--quiet"])
                .arg(&origin)
                .status()
                .unwrap()
                .success()
        );
        for (key, value) in [
            ("uploadpack.allowFilter", "true"),
            ("uploadpack.allowAnySHA1InWant", "true"),
        ] {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(&origin)
                    .args(["config", key, value])
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let remote = format!("file://{}", origin.display());
        let reference = "notes/pages-archives";
        let first = Batch::new(&remote, None, "test-token").unwrap();
        let old = first.write_blob(b"old immutable bytes").unwrap();
        let mut files = BTreeMap::from([("data/library/old.json".into(), old.clone())]);
        let index = b"verified archive index entry\n".repeat(4096);
        let old_index = first.write_index(&index, None).unwrap();
        files.insert("archive-index.v1.json".into(), old_index.clone());
        let head = first
            .push(None, &files, reference, "first archive batch")
            .unwrap();
        drop(first);
        let second = Batch::new(&remote, Some(&head), "test-token").unwrap();
        assert!(
            second.run(&["cat-file", "-e", &old], None).is_err(),
            "a partial clone must not fetch old blob bytes"
        );
        let new = second.write_blob(b"new immutable bytes").unwrap();
        files.insert("data/library/new.json".into(), new);
        let packed = second.write_blob(b"compressed public input bytes").unwrap();
        files.insert("data/public-inputs/source.json.gz".into(), packed);
        let advanced = second
            .push(Some(&head), &files, reference, "second archive batch")
            .unwrap();
        drop(second);
        let third = Batch::new(&remote, Some(&advanced), "test-token").unwrap();
        assert!(third.run(&["cat-file", "-e", &old_index], None).is_err());
        assert!(
            third
                .write_index(b"new index", Some((&old_index, b"corrupt")))
                .is_err()
        );
        let mut updated_index = index.clone();
        updated_index.extend_from_slice(b"one newly verified archive entry\n");
        let updated_blob = third
            .write_index(&updated_index, Some((&old_index, &index)))
            .unwrap();
        assert!(third.run(&["cat-file", "-e", &old_index], None).is_ok());
        assert!(third.run(&["cat-file", "-e", &old], None).is_err());
        files.insert("archive-index.v1.json".into(), updated_blob);
        let advanced = third
            .push(
                Some(&advanced),
                &files,
                reference,
                "update the verified archive index",
            )
            .unwrap();
        let served_index = Command::new("git")
            .arg("-C")
            .arg(&origin)
            .args(["show", &format!("{advanced}:archive-index.v1.json")])
            .output()
            .unwrap();
        assert_eq!(served_index.stdout, updated_index);
        let kept = Command::new("git")
            .arg("-C")
            .arg(&origin)
            .args(["show", &format!("{advanced}:data/library/old.json")])
            .output()
            .unwrap();
        assert_eq!(kept.stdout, b"old immutable bytes");
        let packed = Command::new("git")
            .arg("-C")
            .arg(&origin)
            .args([
                "show",
                &format!("{advanced}:data/public-inputs/source.json.gz"),
            ])
            .output()
            .unwrap();
        assert_eq!(packed.stdout, b"compressed public input bytes");
        let conflicting = Batch::new(&remote, Some(&head), "test-token").unwrap();
        let other = conflicting.write_blob(b"a concurrent batch").unwrap();
        files.insert("data/library/other.json".into(), other);
        assert!(
            conflicting
                .push(Some(&head), &files, reference, "stale writer")
                .is_err()
        );
        let current = Command::new("git")
            .arg("-C")
            .arg(&origin)
            .args(["rev-parse", &format!("refs/{reference}")])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(current.stdout).unwrap().trim(), advanced);
        drop(cleanup);
    }
}
