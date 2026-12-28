use pages_publication_control::archive_store;
use std::{io::Write, path::Path};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("preview-startup") if args.len() == 3 => {
            archive_store::preview_startup(Path::new(&args[2]), std::io::stdin().lock())
                .map(|value| println!("{value}"))
        }
        Some("preview-architecture") if args.len() == 4 => archive_store::preview_architecture(
            Path::new(&args[2]),
            Path::new(&args[3]),
            std::io::stdin().lock(),
        )
        .map(|value| println!("{value}")),
        Some("preview-transport") if args.len() == 3 => {
            archive_store::preview_transport(Path::new(&args[2])).map(|value| println!("{value}"))
        }
        Some("plan") if args.len() == 3 => {
            archive_store::plan(Path::new(&args[2])).map(|value| println!("{value}"))
        }
        Some("publish") if args.len() == 3 => {
            archive_store::publish(Path::new(&args[2])).map(|value| println!("{value}"))
        }
        Some("stage") if args.len() == 4 => {
            archive_store::stage(Path::new(&args[2]), Path::new(&args[3]))
                .map(|value| println!("{value}"))
        }
        Some("fetch") if args.len() == 4 => archive_store::fetch_public(&args[2], &args[3])
            .and_then(|raw| std::io::stdout().write_all(&raw).map_err(|e| e.to_string())),
        Some("fetch-report") if args.len() == 4 => {
            archive_store::fetch_report(&args[2], &args[3]).map(|value| println!("{value}"))
        }
        _ => Err("expected plan SITE, publish SITE, stage SITE OUTPUT, or fetch BASE PATH".into()),
    };
    if let Err(error) = result {
        eprintln!("Pages archive operation failed: {error}");
        std::process::exit(1);
    }
}
