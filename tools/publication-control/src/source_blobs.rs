//! Read Markdown from the blob IDs in a pinned commit's tree. Keep one Git
//! process open for the batch, sending only fixed-width object IDs over stdin.
use pages_publication_control::archive_store::git_blob;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    process::{Command, Stdio},
};

fn read_blob(input: &mut impl BufRead, expected: &str) -> io::Result<String> {
    // cat-file --batch frames arbitrary bytes with an ASCII header and a
    // trailing LF. An absent object has a different header and must fail.
    let mut header = String::new();
    input.take(128).read_line(&mut header)?;
    let length = header
        .strip_prefix(expected)
        .and_then(|tail| tail.strip_prefix(" blob "))
        .and_then(|length| length.strip_suffix('\n'))
        .and_then(|length| length.parse::<usize>().ok())
        .filter(|length| *length <= 100 * 1024 * 1024)
        .ok_or_else(|| io::Error::other(format!("missing or invalid source blob {expected}")))?;
    let mut raw = vec![0; length + 1];
    input.read_exact(&mut raw)?;
    if raw.pop() != Some(b'\n') || git_blob(&raw) != expected {
        return Err(io::Error::other(format!("source blob mismatch {expected}")));
    }
    String::from_utf8(raw).map_err(io::Error::other)
}

pub fn read(repo: &Path, ids: &[String], mut output: impl Write) -> io::Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    if ids.iter().any(|id| {
        id.len() != 40
            || !id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }) {
        return Err(io::Error::other("expected full Git source blob IDs"));
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let result = (|| {
        let mut requests = child.stdin.take().unwrap();
        let mut replies = BufReader::new(child.stdout.take().unwrap());
        // Pair each request with its response so neither pipe can fill while
        // the peer waits to write. Closing stdin ends the batch on errors too.
        for id in ids {
            writeln!(requests, "{id}")?;
            // Frame each document separately to avoid building a second
            // full copy of the corpus. The caller requires a successful exit.
            serde_json::to_writer(&mut output, &read_blob(&mut replies, id)?)?;
            writeln!(output)?;
        }
        drop(requests);
        if !replies.fill_buf()?.is_empty() {
            return Err(io::Error::other("unexpected extra Git source data"));
        }
        output.flush()
    })();
    let status = child.wait()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "source git cat-file failed: {status}"
        )));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing_preserves_order_and_exact_text_including_newlines() {
        let mut data = vec![];
        let texts = [
            "",
            "line one\r\nline two\n",
            "Ω\0without a trailing newline",
        ];
        for text in texts {
            writeln!(
                data,
                "{} blob {}\n{text}",
                git_blob(text.as_bytes()),
                text.len()
            )
            .unwrap();
        }
        let mut input = data.as_slice();
        for text in texts {
            assert_eq!(
                read_blob(&mut input, &git_blob(text.as_bytes())).unwrap(),
                text
            );
        }
        assert!(input.is_empty());
    }

    #[test]
    fn bad_headers_lengths_identity_and_utf8_are_read_failures() {
        let id = git_blob(b"ok");
        for frame in [
            format!("{id} missing\n"),
            format!("{id} tree 2\nok\n"),
            format!("{} blob 2\nok\n", "0".repeat(40)),
            format!("{id} blob 1073741824\n"),
            format!("{id} blob 2\no\n"),
            format!("{id} blob 2\nok!"),
            format!("{id} blob 2\nno\n"),
        ] {
            assert!(read_blob(&mut frame.as_bytes(), &id).is_err());
        }
        let id = git_blob(&[0xff]);
        let bytes = [format!("{id} blob 1\n").as_bytes(), b"\xff\n"].concat();
        assert!(read_blob(&mut bytes.as_slice(), &id).is_err());
    }

    #[test]
    fn only_full_object_ids_reach_git() {
        for value in ["HEAD:file", "a\nb", &"A".repeat(40), &"b".repeat(39)] {
            let error = read(Path::new("."), &[value.into()], io::sink()).unwrap_err();
            assert!(error.to_string().contains("full Git source blob IDs"));
        }
    }
}
