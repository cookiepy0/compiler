mod adapters;
mod cli;
mod core;
mod utils;

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let parsed = match cli::parse(argv) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("Error: {err:#}");
            std::process::exit(2);
        }
    };
    if let Err(err) = cli::run(parsed) {
        if let Some(auth) = err.downcast_ref::<core::builder::AuthPrint>() {
            eprintln!("{}", auth.0);
        } else {
            eprintln!("\nError: {err:#}");
        }
        std::process::exit(1);
    }
}
