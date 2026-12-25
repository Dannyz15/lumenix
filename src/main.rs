//! Lumenix entry point.
//!
//! Starts in the notification area; `--show` opens the flyout at startup and
//! `--tray` keeps it hidden. With `--list`, `--get`, `--set` or `--locate` it
//! runs the command-line check instead; see `cli.rs`. Run with `--fake` to use
//! simulated monitors instead of real ones.
//!
//! On Windows the exe is a GUI program (no terminal window opens, and closing
//! a terminal can't kill the tray app). The command-line modes attach to the
//! terminal they were started from so their output still shows there.

// A GUI-subsystem exe: Windows opens no console window for it.
#![cfg_attr(windows, windows_subsystem = "windows")]

use lumenix::cli;

fn main() -> Result<(), slint::PlatformError> {
    lumenix::monitors::quirks::init();
    let args: Vec<String> = std::env::args().skip(1).collect();

    match cli::parse_args(&args) {
        Ok(cli::Invocation::Ui { fake, show, tray }) => {
            // A Store startup launch has no --tray argument; its startup task
            // activation behaves exactly like --tray.
            let tray = tray || lumenix::autostart::started_from_startup_task();
            lumenix::app::run(fake, show, tray)
        }
        Ok(cli::Invocation::Run { command, fake }) => {
            attach_parent_console();
            if let Err(error) = cli::run(&command, fake, &mut std::io::stdout()) {
                eprintln!("lumenix: {error}");
                std::process::exit(1);
            }
            Ok(())
        }
        Err(error) => {
            attach_parent_console();
            eprintln!("lumenix: {error}");
            std::process::exit(1);
        }
    }
}

/// Lets the command-line modes print to the terminal that started Lumenix.
///
/// A GUI-subsystem exe has no console of its own. Output that is redirected
/// (to a file or a pipe) already has valid handles and is left alone; this
/// only matters when Lumenix is run straight from a terminal.
#[cfg(windows)]
fn attach_parent_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

    // SAFETY: `AttachConsole` takes no pointers. It fails harmlessly when
    // there is no parent console or one is already attached.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

#[cfg(not(windows))]
fn attach_parent_console() {}
