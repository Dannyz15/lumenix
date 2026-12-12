//! Lumenix entry point.
//!
//! Starts in the notification area; `--show` opens the flyout at startup and
//! `--tray` keeps it hidden. With `--list`, `--get` or `--set` it runs the
//! command-line check instead; see `cli.rs`. Run with `--fake` to use
//! simulated monitors instead of real ones.

use lumenix::cli;

fn main() -> Result<(), slint::PlatformError> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    match cli::parse_args(&args) {
        Ok(cli::Invocation::Ui { fake, show, tray }) => lumenix::app::run(fake, show, tray),
        Ok(cli::Invocation::Run { command, fake }) => {
            if let Err(error) = cli::run(&command, fake, &mut std::io::stdout()) {
                eprintln!("lumenix: {error}");
                std::process::exit(1);
            }
            Ok(())
        }
        Err(error) => {
            eprintln!("lumenix: {error}");
            std::process::exit(1);
        }
    }
}
