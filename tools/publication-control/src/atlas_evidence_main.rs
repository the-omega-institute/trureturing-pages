//! Frame Atlas evidence for V8 without constructing a single JS string for the file.
use serde::Deserialize;
use serde_json::{Map, Value, value::RawValue};
use std::io::{self, BufWriter, Read, Write};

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
    let mut bytes = Vec::new();
    io::stdin().lock().read_to_end(&mut bytes)?;
    frame(&bytes, BufWriter::new(io::stdout().lock()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
