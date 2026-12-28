//! Run the two independent offline Atlas simulations on the same compact view.
//! The dependency layout and flow preview share a single mathematical model.
use serde_json::value::RawValue;
use std::{
    ffi::OsStr,
    io::{self, Read, Write},
    process::{Command, Stdio},
    thread,
};

// Match the builder's maximum response, including the outer JSON array.
const LIMIT: usize = 128 * 1024 * 1024;

fn bounded(input: impl Read) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    input.take((LIMIT + 1) as u64).read_to_end(&mut data)?;
    if data.len() > LIMIT {
        return Err(io::Error::other("Atlas layout message exceeds 128 MiB"));
    }
    Ok(data)
}

fn simulate(node: &OsStr, kind: &str, input: &[u8]) -> io::Result<Vec<u8>> {
    let mut child = Command::new(node)
        .args(["build_atlas_layout.mjs", kind])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    // Each simulation consumes the complete input before emitting coordinates.
    let written = child.stdin.take().unwrap().write_all(input);
    let output = bounded(child.stdout.take().unwrap());
    let status = child.wait()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "Atlas {kind} simulation failed: {status}"
        )));
    }
    written?;
    output
}

fn write_pair(
    positions: io::Result<Vec<u8>>,
    directed: io::Result<Vec<u8>>,
    output: impl Write,
) -> io::Result<()> {
    // Keep the original floating-point spelling and key order. Emit nothing
    // unless both simulations finished and returned complete JSON values.
    let (positions, directed) = (positions?, directed?);
    if positions.len() + directed.len() + 3 > LIMIT {
        return Err(io::Error::other("Combined Atlas layout exceeds 128 MiB"));
    }
    let pair: [&RawValue; 2] = [
        serde_json::from_slice(&positions)?,
        serde_json::from_slice(&directed)?,
    ];
    serde_json::to_writer(output, &pair)?;
    Ok(())
}

fn main() -> io::Result<()> {
    let node = std::env::args_os()
        .nth(1)
        .ok_or_else(|| io::Error::other("missing Node executable"))?;
    let input = bounded(io::stdin().lock())?;
    thread::scope(|scope| {
        let positions = scope.spawn(|| simulate(&node, "positions", &input));
        let directed = simulate(&node, "directed", &input);
        let positions = positions
            .join()
            .map_err(|_| io::Error::other("Atlas position worker panicked"))?;
        write_pair(positions, directed, io::stdout().lock())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retains_key_order_and_coordinate_spelling() {
        let mut out = Vec::new();
        write_pair(
            Ok(br#"{"Z":-1.25e-8,"A":4.00}"#.to_vec()),
            Ok(br#"{"dependency_positions":{},"flowPreview":{"nodes":[]}}"#.to_vec()),
            &mut out,
        )
        .unwrap();
        assert_eq!(
            out,
            br#"[{"Z":-1.25e-8,"A":4.00},{"dependency_positions":{},"flowPreview":{"nodes":[]}}]"#
        );
    }

    #[test]
    fn a_failed_or_incomplete_worker_produces_no_output() {
        let valid = || Ok(b"{}".to_vec());
        let failed = || Err(io::Error::other("worker exited"));
        for (positions, directed) in [
            (failed(), valid()),
            (valid(), failed()),
            (Ok(b"{".to_vec()), valid()),
            (valid(), Ok(b"{} extra".to_vec())),
        ] {
            let mut out = Vec::new();
            assert!(write_pair(positions, directed, &mut out).is_err());
            assert!(out.is_empty());
        }
    }
}
