//! `billow` CLI executable entry point (console subsystem on Windows -> packaged as `billow.com`).

use std::io::{self, BufReader};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    let code = billow_cli::run_from_os_args(&args, BufReader::new(stdin.lock()), &mut stdout, &mut stderr);
    std::process::exit(code);
}
