use pages_publication_control::history_read;
fn main() {
    let args: Vec<_> = std::env::args().collect();
    let result = if args.len() == 3 {
        history_read::fetch(&args[1], &args[2])
    } else {
        Err("expected history base and path".into())
    };
    match result {
        Ok(value) => println!("{value}"),
        Err(error) => {
            eprintln!("Public history read failed: {error}");
            std::process::exit(1);
        }
    }
}
