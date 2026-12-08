use pages_publication_control::{archive_cache, build_inputs, timeline};
use std::{
    io::{Read, Write},
    path::Path,
};
fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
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
        Some("append-timeline" | "generation-paths") if args.len() == 2 => {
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
                if args[1] == "append-timeline" {
                    timeline::append(&value)?
                } else {
                    build_inputs::generation_paths(&value)?
                }
            );
        }
        _ => return Err("expected retain SITE CACHE, read CACHE PATH, or append-timeline".into()),
    }
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("Incremental archive operation failed: {error}");
        std::process::exit(1);
    }
}
