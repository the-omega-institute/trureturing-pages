use pages_publication_control::{archive_cache, build_inputs, refresh, timeline};
use std::{
    io::{Read, Write},
    path::Path,
};
mod source_blobs;

fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("read-source-blobs") if args.len() == 3 => {
            let ids: Vec<String> = serde_json::from_reader(std::io::stdin().lock())
                .map_err(|e| e.to_string())?;
            source_blobs::read(Path::new(&args[2]), &ids, std::io::BufWriter::new(std::io::stdout().lock()))
                .map_err(|e| e.to_string())?;
        }
        Some("verify-cached-snapshots") if args.len() == 3 => {
            let mut raw = Vec::new();
            std::io::stdin().take(512 * 1024 * 1024 + 1).read_to_end(&mut raw)
                .map_err(|e| e.to_string())?;
            if raw.len() > 512 * 1024 * 1024 {
                return Err("snapshot index exceeds bound".into());
            }
            let entries: Vec<_> = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
            let hits = archive_cache::verify_cached_snapshots(Path::new(&args[2]), &entries)?;
            println!("{}", serde_json::json!(hits));
        }
        Some("verify-snapshot") if args.len() == 5 => {
            archive_cache::verify_snapshot(std::io::stdin().lock(), &args[2], &args[3], &args[4])?;
        }
        Some("retain") if args.len() == 4 => {
            let (count, bytes) = archive_cache::retain(Path::new(&args[2]), Path::new(&args[3]))?;
            println!(
                "Retained {count} immutable archive objects ({bytes} bytes) for incremental reuse"
            );
        }
        Some("read") if args.len() == 4 => {
            match archive_cache::read(Path::new(&args[2]), &args[3])? {
                Some(raw) => std::io::stdout()
                    .write_all(&raw)
                    .map_err(|e| e.to_string())?,
                None => std::process::exit(3),
            }
        }
        Some("read-bound") if args.len() == 5 => {
            match archive_cache::read_bound(Path::new(&args[2]), &args[3], &args[4])? {
                Some(raw) => std::io::stdout()
                    .write_all(&raw)
                    .map_err(|e| e.to_string())?,
                None => std::process::exit(3),
            }
        }
        Some("append-timeline" | "generation-paths" | "refresh-needed" | "input-proof")
            if args.len() == 2 =>
        {
            let mut raw = vec![];
            std::io::stdin()
                .take(512 * 1024 * 1024 + 1)
                .read_to_end(&mut raw)
                .map_err(|e| e.to_string())?;
            if raw.len() > 512 * 1024 * 1024 {
                return Err("timeline input exceeds bound".into());
            }
            let value = serde_json::from_slice(&raw).map_err(|_| "invalid timeline input")?;
            println!(
                "{}",
                match args[1].as_str() {
                    "append-timeline" => timeline::append(&value)?,
                    "generation-paths" => build_inputs::generation_paths(&value)?,
                    "refresh-needed" => refresh::observe(&value)?,
                    _ => refresh::proof(&value["inputs"], &value["manifest"])?,
                }
            );
        }
        _ => return Err("expected retain SITE CACHE, read CACHE PATH, verify-snapshot PATH RELEASE GRAPH, or append-timeline".into()),
    }
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("Incremental archive operation failed: {error}");
        std::process::exit(1);
    }
}
