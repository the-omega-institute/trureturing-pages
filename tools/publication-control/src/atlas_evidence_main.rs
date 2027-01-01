//! Frame Atlas evidence for V8 without constructing a single JS string for the file.
use serde::Deserialize;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value, value::RawValue};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    path::Path,
};

// The builder retains only admission summaries in V8. Full records travel
// through one bounded pipe record and then a single detail shard at a time.
struct Spool<'a, W> {
    output: &'a mut W,
    routes: HashMap<String, Vec<usize>>,
    shards: Vec<BufWriter<File>>,
    seen: HashSet<String>,
    count: usize,
}

impl<W: Write> Spool<'_, W> {
    fn node(&mut self, raw: &RawValue) -> Result<(), Box<dyn std::error::Error>> {
        #[derive(Deserialize)]
        struct Identity {
            repo_path: String,
        }
        let identity: Identity = serde_json::from_str(raw.get())?;
        if !self.seen.insert(identity.repo_path.clone()) {
            return Err("Duplicate Lean evidence path.".into());
        }
        let row = raw.get().replace(['\r', '\n'], " ");
        if let Some(shards) = self.routes.get(&identity.repo_path) {
            for &shard in shards {
                writeln!(self.shards[shard], "{row}")?;
            }
        }
        writeln!(self.output, "[0,{row}]")?;
        self.count += 1;
        Ok(())
    }
}

struct Nodes<'a, 'b, W>(&'a mut Spool<'b, W>);
impl<'de, W: Write> DeserializeSeed<'de> for Nodes<'_, '_, W> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_seq(self)
    }
}
impl<'de, W: Write> Visitor<'de> for Nodes<'_, '_, W> {
    type Value = ();
    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("an array of Atlas evidence records")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(node) = seq.next_element::<Box<RawValue>>()? {
            self.0.node(&node).map_err(de::Error::custom)?;
        }
        Ok(())
    }
}

impl<'de, W: Write> DeserializeSeed<'de> for &mut Spool<'_, W> {
    type Value = Map<String, Value>;
    fn deserialize<D: de::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}
impl<'de, W: Write> Visitor<'de> for &mut Spool<'_, W> {
    type Value = Map<String, Value>;
    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("an Atlas evidence document")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut metadata = Map::new();
        let mut nodes = false;
        while let Some(key) = map.next_key::<String>()? {
            if key == "nodes" {
                if nodes {
                    return Err(de::Error::duplicate_field("nodes"));
                }
                nodes = true;
                map.next_value_seed(Nodes(self))?;
            } else {
                metadata.insert(key, map.next_value()?);
            }
        }
        if !nodes {
            return Err(de::Error::missing_field("nodes"));
        }
        Ok(metadata)
    }
}

fn spool(
    input: impl Read,
    output: &mut impl Write,
    directory: &Path,
    routes: HashMap<String, Vec<usize>>,
) -> Result<(), Box<dyn std::error::Error>> {
    if routes.values().flatten().any(|&shard| shard >= 64) {
        return Err("Invalid Atlas detail shard.".into());
    }
    let mut state = Spool {
        output,
        routes,
        shards: (0..64)
            .map(|shard| File::create(directory.join(format!("{shard}.jsonl"))).map(BufWriter::new))
            .collect::<io::Result<_>>()?,
        seen: HashSet::new(),
        count: 0,
    };
    let mut reader = serde_json::Deserializer::from_reader(BufReader::new(input));
    let metadata = (&mut state).deserialize(&mut reader)?;
    reader.end()?;
    for shard in &mut state.shards {
        shard.flush()?;
    }
    // Completion is a footer, emitted only after every record, the trailing
    // document and all shard writes succeed. Partial streams are never admitted.
    serde_json::to_writer(&mut state.output, &(1, metadata, state.count))?;
    writeln!(state.output)?;
    state.output.flush()?;
    Ok(())
}

#[derive(Deserialize)]
struct Evidence<'a> {
    #[serde(borrow)]
    nodes: Vec<&'a RawValue>,
    #[serde(flatten)]
    metadata: Map<String, Value>,
}

fn frame(bytes: &[u8], mut output: impl Write) -> Result<(), Box<dyn std::error::Error>> {
    // Borrow ranges from the validated document. Preserve declaration key order
    // and number spelling because the resulting detail shards are content addressed.
    let evidence: Evidence = serde_json::from_slice(bytes)?;
    serde_json::to_writer(&mut output, &(evidence.metadata, evidence.nodes.len()))?;
    writeln!(output)?;
    for node in evidence.nodes {
        // Literal line breaks can occur only in whitespace between JSON tokens.
        // Single-character searches use fast ASCII scans for the common case
        // of a compact production record with no literal line breaks.
        let row = node.get();
        if row.contains('\r') || row.contains('\n') {
            writeln!(output, "{}", row.replace(['\r', '\n'], " "))?;
        } else {
            writeln!(output, "{row}")?;
        }
    }
    output.flush()?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if let [mode, directory, routes] = args.as_slice()
        && mode == "--spool"
    {
        return spool(
            io::stdin().lock(),
            &mut BufWriter::new(io::stdout().lock()),
            Path::new(directory),
            serde_json::from_slice(&fs::read(routes)?)?,
        );
    }
    if !args.is_empty() {
        return Err("Usage: pages-atlas-evidence [--spool DIRECTORY ROUTES]".into());
    }
    let mut bytes = Vec::new();
    io::stdin().lock().read_to_end(&mut bytes)?;
    frame(&bytes, BufWriter::new(io::stdout().lock()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Directory(std::path::PathBuf);
    impl Directory {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "atlas-spool-test-{}-{}-{}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn spool_preserves_complete_records_and_routes_shared_paths_to_each_shard() {
        let directory = Directory::new();
        let raw = br#"{"nodes":[
            {"repo_path":"A.lean","declarations":[{"z":1.00,"a":"proof\n\""}]},
            {"repo_path":"B.lean","declarations":[]},
            {"repo_path":"outside.lean","eligible":false}
        ],"coverage":"available"}"#;
        let mut output = Vec::new();
        spool(
            raw.as_slice(),
            &mut output,
            &directory.0,
            HashMap::from([("A.lean".into(), vec![0, 7]), ("B.lean".into(), vec![7])]),
        )
        .unwrap();
        let rows = std::str::from_utf8(&output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 4);
        assert!(rows[..3].iter().all(|row| row[0] == 0));
        assert_eq!(rows[3], json!([1, {"coverage":"available"}, 3]));
        let first = fs::read_to_string(directory.0.join("0.jsonl")).unwrap();
        assert!(first.contains(r#""declarations":[{"z":1.00,"a":"proof\n\""}]"#));
        let shared = fs::read_to_string(directory.0.join("7.jsonl")).unwrap();
        assert!(shared.starts_with(&first));
        assert_eq!(shared.lines().count(), 2);
        assert_eq!(fs::metadata(directory.0.join("1.jsonl")).unwrap().len(), 0);
    }

    #[test]
    fn malformed_spools_never_emit_a_completion_footer() {
        for raw in [
            "{}",
            r#"{"nodes":{}}"#,
            r#"{"nodes":[],"nodes":[]}"#,
            r#"{"nodes":[{"repo_path":"A"},{"repo_path":"A"}]}"#,
            r#"{"nodes":[{"repo_path":"A"},{}]}"#,
            r#"{"nodes":[{"repo_path":"A"}]"#,
            r#"{"nodes":[]} trailing"#,
        ] {
            let directory = Directory::new();
            let mut output = Vec::new();
            assert!(spool(raw.as_bytes(), &mut output, &directory.0, HashMap::new()).is_err());
            assert!(
                std::str::from_utf8(&output)
                    .unwrap()
                    .lines()
                    .all(|row| row.starts_with("[0,"))
            );
        }
    }

    #[test]
    fn records_retain_order_nested_values_and_multiline_whitespace() {
        let raw = br#"{"nodes": [
          {"z": 1.00, "a": "}, {\n\"nested\""},
          {
            "declarations": [{"axioms":[]}]
          }
        ], "coverage":"available"}"#;
        let mut out = Vec::new();
        frame(raw, &mut out).unwrap();
        let lines = std::str::from_utf8(&out)
            .unwrap()
            .lines()
            .collect::<Vec<_>>();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], r#"[{"coverage":"available"},2]"#);
        assert_eq!(lines[1], r#"{"z": 1.00, "a": "}, {\n\"nested\""}"#);
        assert_eq!(
            serde_json::from_str::<Value>(lines[2]).unwrap(),
            json!({"declarations":[{"axioms":[]}]})
        );
    }

    #[test]
    fn framing_replaces_cr_and_lf_only_outside_json_strings() {
        for separator in ["\r", "\n", "\r\n"] {
            let input = format!("{{\"nodes\":[{{{separator}\"name\":\"a\\r\\nb\"}}]}}");
            let mut out = Vec::new();
            frame(input.as_bytes(), &mut out).unwrap();
            let spaces = " ".repeat(separator.len());
            assert_eq!(
                out,
                format!("[{{}},1]\n{{{spaces}\"name\":\"a\\r\\nb\"}}\n").as_bytes()
            );
        }
    }

    #[test]
    fn invalid_input_never_emits_a_partial_inventory() {
        for raw in [
            "{}",
            r#"{"nodes":{}}"#,
            r#"{"nodes":[{}, "#,
            r#"{"nodes":[],"nodes":[]}"#,
            r#"{"nodes":[]} trailing"#,
        ] {
            let mut out = Vec::new();
            assert!(frame(raw.as_bytes(), &mut out).is_err());
            assert!(out.is_empty());
        }
    }
}
