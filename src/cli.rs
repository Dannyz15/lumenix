//! Command-line mode.
//!
//! A small check tool for real screens before the UI can do the same: list
//! every monitor, read one VCP feature and write one. `main` starts in the
//! notification area when no CLI command is given, so the app still starts as
//! usual. `--locate` asks Windows for the rounded location used by
//! sunrise/sunset mode.

use std::collections::HashSet;
use std::fmt;
use std::io::Write;

use crate::location::{self, LocationError};
use crate::monitors::{
    Backend, BackendKind, Error as MonitorError, MonitorInfo, VcpCode, VcpValue, caps,
    ddc::DdcBackend, fake::FakeBackend, usb_hid::UsbHidBackend, vcp, wmi::WmiBackend,
};

/// Usage text, shown with every argument error.
pub const USAGE: &str = "\
Usage:
  lumenix                        Start in the notification area
  lumenix --show                 Start with the flyout open
  lumenix --tray                 Start with only the notification-area icon
  lumenix --list                 List every monitor and its controls
  lumenix --get <monitor> <code>
  lumenix --set <monitor> <code> <value>
  lumenix --locate               Print the approximate location from Windows

<monitor> is the 1-based number from --list, or the monitor's ID.
<code> is a hexadecimal VCP code, with or without 0x (for example 0x10).
<value> is a decimal number, within the range the monitor reports.

Add --fake to use simulated monitors instead of real hardware.
";

/// What the command line asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Show every monitor, its brightness and its supported VCP codes.
    List,
    /// Read one VCP feature.
    Get { monitor: String, code: VcpCode },
    /// Write one VCP feature, then read it back.
    Set {
        monitor: String,
        code: VcpCode,
        value: u16,
    },
    /// Ask Windows for the rounded location used by sunrise/sunset mode.
    Locate,
}

/// The result of parsing the arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invocation {
    /// No CLI command was given: start in the notification area.
    Ui {
        fake: bool,
        /// Open the flyout even if the config says to start hidden.
        show: bool,
        /// Stay in the tray even if the config says to open the flyout.
        tray: bool,
    },
    /// Run one command, then exit.
    Run { command: Command, fake: bool },
}

/// Errors from argument parsing and monitor operations.
#[derive(Debug)]
pub enum Error {
    /// The arguments could not be understood. The message includes the usage.
    Usage(String),
    /// A monitor operation failed.
    Monitor(MonitorError),
    /// No monitor matched the requested number or ID.
    UnknownMonitor { selector: String, available: usize },
    /// The monitor is connected but does not answer DDC/CI.
    Silent { name: String },
    /// Windows did not provide a location.
    Location(LocationError),
    /// Writing to the terminal failed.
    Output(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Usage(message) => f.write_str(message),
            Error::Monitor(error) => error.fmt(f),
            Error::UnknownMonitor {
                selector,
                available,
            } => write!(
                f,
                "no monitor matches {selector:?} ({available} monitor(s) available; use --list)"
            ),
            Error::Silent { name } => write!(
                f,
                "{name} is not answering DDC/CI; use software dimming in the app"
            ),
            Error::Location(error) => error.fmt(f),
            Error::Output(error) => write!(f, "cannot write output: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Monitor(error) => Some(error),
            Error::Location(error) => Some(error),
            Error::Output(error) => Some(error),
            Error::Usage(_) | Error::UnknownMonitor { .. } | Error::Silent { .. } => None,
        }
    }
}

impl From<MonitorError> for Error {
    fn from(error: MonitorError) -> Self {
        Error::Monitor(error)
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Error::Output(error)
    }
}

/// Parse the arguments, without touching any hardware.
///
/// `--fake` may appear anywhere. Exactly one of `--list`, `--get`, `--set` or
/// `--locate` selects a command; none of them means the app starts in the
/// notification area. `--show` opens the flyout at startup and `--tray` keeps
/// it hidden; both only apply to the UI.
pub fn parse_args(args: &[String]) -> Result<Invocation, Error> {
    let mut fake = false;
    let mut show = false;
    let mut tray = false;
    let mut command = None;
    let mut operands = Vec::new();

    for arg in args {
        match arg.as_str() {
            "--fake" => fake = true,
            "--show" => show = true,
            "--tray" => tray = true,
            flag @ ("--list" | "--get" | "--set" | "--locate") => {
                if let Some(previous) = command {
                    return Err(usage_error(format!(
                        "only one command can be used, but got {previous} and {flag}"
                    )));
                }
                command = Some(flag);
            }
            unknown if unknown.starts_with('-') => {
                return Err(usage_error(format!("unknown option {unknown:?}")));
            }
            operand => operands.push(operand),
        }
    }

    if show && tray {
        return Err(usage_error("--show and --tray cannot be used together"));
    }

    let Some(flag) = command else {
        return if operands.is_empty() {
            Ok(Invocation::Ui { fake, show, tray })
        } else {
            Err(usage_error(format!(
                "unexpected argument {:?}: no command given",
                operands[0]
            )))
        };
    };

    if show || tray {
        return Err(usage_error(
            "--show and --tray only apply when opening the window",
        ));
    }

    let command = match flag {
        "--list" => {
            if !operands.is_empty() {
                return Err(usage_error(format!(
                    "--list takes no arguments, but got {:?}",
                    operands.join(" ")
                )));
            }
            Command::List
        }
        "--get" => {
            let [monitor, code] = operands.as_slice() else {
                return Err(usage_error("--get needs a monitor and a VCP code"));
            };
            Command::Get {
                monitor: (*monitor).to_owned(),
                code: parse_code(code)?,
            }
        }
        "--set" => {
            let [monitor, code, value] = operands.as_slice() else {
                return Err(usage_error("--set needs a monitor, a VCP code and a value"));
            };
            Command::Set {
                monitor: (*monitor).to_owned(),
                code: parse_code(code)?,
                value: parse_value(value)?,
            }
        }
        "--locate" => {
            if !operands.is_empty() {
                return Err(usage_error(format!(
                    "--locate takes no arguments, but got {:?}",
                    operands.join(" ")
                )));
            }
            Command::Locate
        }
        _ => return Err(usage_error("internal error: unknown command")),
    };

    Ok(Invocation::Run { command, fake })
}

fn usage_error(message: impl Into<String>) -> Error {
    Error::Usage(format!("{}\n\n{USAGE}", message.into()))
}

/// Parse a VCP code written in hexadecimal, with or without `0x`.
fn parse_code(text: &str) -> Result<VcpCode, Error> {
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    u8::from_str_radix(digits, 16).map(VcpCode).map_err(|_| {
        usage_error(format!(
            "invalid VCP code {text:?}: expected hexadecimal like 0x10"
        ))
    })
}

/// Parse a decimal VCP value.
fn parse_value(text: &str) -> Result<u16, Error> {
    text.parse::<u16>().map_err(|_| {
        usage_error(format!(
            "invalid value {text:?}: expected a decimal number from 0 to 65535"
        ))
    })
}

/// Create the backends the app uses, real or simulated.
pub fn create_backends(fake: bool) -> Vec<Box<dyn Backend>> {
    if fake {
        vec![Box::new(FakeBackend::user_setup())]
    } else {
        vec![
            Box::new(DdcBackend::new()),
            Box::new(WmiBackend::new()),
            Box::new(UsbHidBackend::new()),
        ]
    }
}

/// Run a command on fresh backends (real hardware unless `fake` is set).
pub fn run(command: &Command, fake: bool, out: &mut dyn Write) -> Result<(), Error> {
    let mut backends = create_backends(fake);
    execute(command, &mut backends, out)
}

/// Run a command on the given backends. Tests inject a [`FakeBackend`] here.
pub fn execute(
    command: &Command,
    backends: &mut [Box<dyn Backend>],
    out: &mut dyn Write,
) -> Result<(), Error> {
    match command {
        Command::List => list(backends, out),
        Command::Get { monitor, code } => {
            let found = find_monitor(backends, monitor)?;
            ensure_answering(&found)?;
            let value = backend_mut(backends, found.backend)?.get_vcp(&found.info.id, *code)?;
            print_value(out, &found, *code, value)
        }
        Command::Set {
            monitor,
            code,
            value,
        } => {
            // Never let a factory reset reach a monitor, whatever the backend.
            if *code == vcp::FACTORY_RESET {
                return Err(MonitorError::Refused(
                    "factory reset needs explicit user confirmation",
                )
                .into());
            }
            let found = find_monitor(backends, monitor)?;
            ensure_answering(&found)?;
            let backend = backend_mut(backends, found.backend)?;
            backend.set_vcp(&found.info.id, *code, *value)?;
            let value = backend.get_vcp(&found.info.id, *code)?;
            print_value(out, &found, *code, value)
        }
        Command::Locate => {
            let coordinates = location::request().map_err(Error::Location)?;
            writeln!(
                out,
                "latitude {:.2}, longitude {:.2}",
                coordinates.latitude, coordinates.longitude
            )?;
            Ok(())
        }
    }
}

/// A monitor and the backend that controls it.
struct Candidate {
    info: MonitorInfo,
    backend: usize,
}

/// List the monitors of every backend, skipping duplicates.
fn collect_monitors(
    backends: &mut [Box<dyn Backend>],
) -> (Vec<Candidate>, Vec<(BackendKind, MonitorError)>) {
    let mut monitors = Vec::new();
    let mut warnings = Vec::new();
    let mut seen = HashSet::new();

    for (index, backend) in backends.iter_mut().enumerate() {
        let kind = backend.kind();
        match backend.enumerate() {
            Ok(infos) => {
                for info in infos {
                    // Two backends can list the same monitor. A backend that can
                    // control it wins over one that only sees it as silent.
                    if seen.insert(info.id.clone()) {
                        monitors.push(Candidate {
                            info,
                            backend: index,
                        });
                    } else if let Some(existing) =
                        monitors.iter_mut().find(|found| found.info.id == info.id)
                        && existing.info.silent
                        && !info.silent
                    {
                        *existing = Candidate {
                            info,
                            backend: index,
                        };
                    }
                }
            }
            // One backend failing (say, no WMI on a desktop) shouldn't hide the others.
            Err(error) => warnings.push((kind, error)),
        }
    }

    (monitors, warnings)
}

fn find_monitor(backends: &mut [Box<dyn Backend>], selector: &str) -> Result<Candidate, Error> {
    let (monitors, _warnings) = collect_monitors(backends);
    select_monitor(&monitors, selector)
}

fn select_monitor(monitors: &[Candidate], selector: &str) -> Result<Candidate, Error> {
    // A number is the 1-based position from `--list`; anything else is an ID.
    let by_number = selector
        .parse::<usize>()
        .ok()
        .and_then(|number| number.checked_sub(1))
        .and_then(|index| monitors.get(index));
    let found = by_number.or_else(|| monitors.iter().find(|found| found.info.id.0 == selector));

    match found {
        Some(found) => Ok(Candidate {
            info: found.info.clone(),
            backend: found.backend,
        }),
        None => Err(Error::UnknownMonitor {
            selector: selector.to_owned(),
            available: monitors.len(),
        }),
    }
}

fn backend_mut(
    backends: &mut [Box<dyn Backend>],
    index: usize,
) -> Result<&mut Box<dyn Backend>, Error> {
    backends
        .get_mut(index)
        .ok_or_else(|| Error::Usage("internal error: the monitor's backend is missing".into()))
}

/// Refuse `--get` and `--set` on a screen that doesn't answer DDC/CI, instead
/// of making the backend retry requests it can't answer.
fn ensure_answering(found: &Candidate) -> Result<(), Error> {
    if found.info.silent {
        return Err(Error::Silent {
            name: found.info.name.clone(),
        });
    }
    Ok(())
}

fn list(backends: &mut [Box<dyn Backend>], out: &mut dyn Write) -> Result<(), Error> {
    let (monitors, warnings) = collect_monitors(backends);

    if monitors.is_empty() {
        writeln!(out, "No monitors found.")?;
    }

    for (index, found) in monitors.iter().enumerate() {
        let info = &found.info;
        writeln!(out, "[{}] {} [{}]", index + 1, info.name, info.kind.badge())?;
        writeln!(out, "    id: {}", info.id)?;
        if info.silent {
            writeln!(
                out,
                "    DDC/CI: not answering (software dimming in the app)"
            )?;
            writeln!(out)?;
            continue;
        }

        let brightness = backend_mut(backends, found.backend)?.get_brightness(&info.id);
        match brightness {
            Ok(value) => writeln!(out, "    brightness: {}/{}", value.current, value.max)?,
            Err(error) => writeln!(out, "    brightness: unavailable ({error})")?,
        }

        let capabilities = backend_mut(backends, found.backend)?.capabilities(&info.id);
        match capabilities {
            Ok(Some(text)) => match caps::parse(&text) {
                Ok(parsed) => writeln!(out, "    VCP: {}", supported_codes(&parsed))?,
                Err(error) => writeln!(out, "    VCP: unreadable ({error})")?,
            },
            Ok(None) => writeln!(out, "    VCP: none reported")?,
            Err(error) => writeln!(out, "    VCP: unavailable ({error})")?,
        }
        writeln!(out)?;
    }

    for (kind, error) in warnings {
        writeln!(out, "warning: {} backend: {error}", kind.badge())?;
    }

    Ok(())
}

/// Format the parsed VCP codes, with their allowed values where the monitor
/// declared them.
fn supported_codes(capabilities: &caps::Capabilities) -> String {
    let codes: Vec<String> = capabilities
        .vcp
        .iter()
        .map(|(code, allowed)| {
            if allowed.is_empty() {
                code.to_string()
            } else {
                let values: Vec<String> = allowed
                    .iter()
                    .map(|value| format!("0x{value:02X}"))
                    .collect();
                format!("{code}({})", values.join(" "))
            }
        })
        .collect();

    if codes.is_empty() {
        "none".to_owned()
    } else {
        codes.join(", ")
    }
}

fn print_value(
    out: &mut dyn Write,
    found: &Candidate,
    code: VcpCode,
    value: VcpValue,
) -> Result<(), Error> {
    writeln!(
        out,
        "{}: {code} = {}/{}",
        found.info.name, value.current, value.max
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitors::MonitorId;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn fake_backends() -> Vec<Box<dyn Backend>> {
        vec![Box::new(FakeBackend::user_setup())]
    }

    fn run(command: &Command, backends: &mut [Box<dyn Backend>]) -> Result<String, Error> {
        let mut out = Vec::new();
        execute(command, backends, &mut out)?;
        String::from_utf8(out).map_err(|error| Error::Usage(error.to_string()))
    }

    fn msi_id() -> String {
        r"DISPLAY\CND60D2\FAKE".to_owned()
    }

    #[test]
    fn no_arguments_start_in_the_notification_area() -> Result<(), Error> {
        assert_eq!(
            parse_args(&args(&[]))?,
            Invocation::Ui {
                fake: false,
                show: false,
                tray: false,
            }
        );
        assert_eq!(
            parse_args(&args(&["--fake"]))?,
            Invocation::Ui {
                fake: true,
                show: false,
                tray: false,
            }
        );
        assert_eq!(
            parse_args(&args(&["--show", "--fake"]))?,
            Invocation::Ui {
                fake: true,
                show: true,
                tray: false,
            }
        );
        assert_eq!(
            parse_args(&args(&["--tray", "--fake"]))?,
            Invocation::Ui {
                fake: true,
                show: false,
                tray: true,
            }
        );
        Ok(())
    }

    #[test]
    fn parses_every_command() -> Result<(), Error> {
        assert_eq!(
            parse_args(&args(&["--fake", "--list"]))?,
            Invocation::Run {
                command: Command::List,
                fake: true
            }
        );
        assert_eq!(
            parse_args(&args(&["--get", "1", "0x10"]))?,
            Invocation::Run {
                command: Command::Get {
                    monitor: "1".into(),
                    code: vcp::BRIGHTNESS,
                },
                fake: false,
            }
        );
        assert_eq!(
            parse_args(&args(&["--locate"]))?,
            Invocation::Run {
                command: Command::Locate,
                fake: false,
            }
        );
        assert_eq!(
            parse_args(&args(&[
                r"DISPLAY\CND60D2\FAKE",
                "--set",
                "0X12",
                "75",
                "--fake"
            ]))?,
            Invocation::Run {
                command: Command::Set {
                    monitor: msi_id(),
                    code: vcp::CONTRAST,
                    value: 75,
                },
                fake: true,
            }
        );
        Ok(())
    }

    #[test]
    fn rejects_invalid_arguments() {
        for invalid in [
            vec!["--get"],
            vec!["--get", "1"],
            vec!["--set", "1", "0x10"],
            vec!["--set", "1", "0x10", "not-a-number"],
            vec!["--get", "1", "zz"],
            vec!["--list", "extra"],
            vec!["--locate", "extra"],
            vec!["--wat"],
            vec!["--list", "--show"],
            vec!["--locate", "--show"],
            vec!["--show", "--get", "1", "0x10"],
            vec!["--tray", "--list"],
            vec!["--show", "--tray"],
            vec!["--tray", "--show", "--fake"],
            vec!["--list", "--get", "1", "0x10"],
            vec!["--list", "--locate"],
            vec!["1"],
        ] {
            let result = parse_args(&args(&invalid));
            assert!(
                matches!(result, Err(Error::Usage(_))),
                "expected a usage error for {invalid:?}, got {result:?}"
            );
        }
    }

    #[test]
    fn list_shows_all_simulated_monitors() -> Result<(), Error> {
        let mut backends = fake_backends();
        let output = run(&Command::List, &mut backends)?;

        for expected in [
            "MSI PRO MP251",
            "Laptop screen",
            "Fake Picture Monitor",
            "Apple Studio Display (fake)",
            &msi_id(),
            r"DISPLAY\CMN1621\FAKE",
            r"DISPLAY\FAK0110\FAKE",
            r"USB\VID_05AC&PID_1114\FAKE",
            "[Fake]",
            "[USB]",
            "50/100",
            "80/100",
            "65/100",
            "60/100",
            "0x10",
            "0x14(0x04 0x05 0x08 0x0B)",
            "0xDC(0x00 0x01 0x03 0x05)",
        ] {
            assert!(
                output.contains(expected),
                "list output is missing {expected:?}:\n{output}"
            );
        }
        Ok(())
    }

    #[test]
    fn set_then_get_round_trips() -> Result<(), Error> {
        let mut backends = fake_backends();
        let set = run(
            &Command::Set {
                monitor: "1".into(),
                code: vcp::BRIGHTNESS,
                value: 30,
            },
            &mut backends,
        )?;
        assert!(set.contains("0x10 = 30/100"), "{set}");

        let get = run(
            &Command::Get {
                monitor: "1".into(),
                code: vcp::BRIGHTNESS,
            },
            &mut backends,
        )?;
        assert!(get.contains("0x10 = 30/100"), "{get}");
        Ok(())
    }

    #[test]
    fn a_monitor_can_be_selected_by_id() -> Result<(), Error> {
        let mut backends = fake_backends();
        let output = run(
            &Command::Get {
                monitor: msi_id(),
                code: vcp::CONTRAST,
            },
            &mut backends,
        )?;
        assert!(output.contains("0x12 = 70/100"), "{output}");
        Ok(())
    }

    #[test]
    fn factory_reset_is_refused() {
        let mut backends = fake_backends();
        let result = execute(
            &Command::Set {
                monitor: "1".into(),
                code: vcp::FACTORY_RESET,
                value: 1,
            },
            &mut backends,
            &mut Vec::new(),
        );

        assert!(
            matches!(result, Err(Error::Monitor(MonitorError::Refused(_)))),
            "expected a refusal, got {result:?}"
        );
    }

    #[test]
    fn unknown_monitor_is_reported() {
        let mut backends = fake_backends();
        let result = execute(
            &Command::Get {
                monitor: "9".into(),
                code: vcp::BRIGHTNESS,
            },
            &mut backends,
            &mut Vec::new(),
        );

        assert!(
            matches!(result, Err(Error::UnknownMonitor { available: 4, .. })),
            "expected an unknown-monitor error, got {result:?}"
        );
    }

    #[test]
    fn backend_errors_are_reported() {
        let mut backends = fake_backends();
        let unsupported = execute(
            &Command::Get {
                monitor: "1".into(),
                code: vcp::DISPLAY_MODE,
            },
            &mut backends,
            &mut Vec::new(),
        );
        assert!(
            matches!(
                unsupported,
                Err(Error::Monitor(MonitorError::Unsupported(code))) if code == vcp::DISPLAY_MODE
            ),
            "expected an unsupported-code error, got {unsupported:?}"
        );

        let out_of_range = execute(
            &Command::Set {
                monitor: "1".into(),
                code: vcp::BRIGHTNESS,
                value: 101,
            },
            &mut backends,
            &mut Vec::new(),
        );
        assert!(
            matches!(
                out_of_range,
                Err(Error::Monitor(MonitorError::OutOfRange { .. }))
            ),
            "expected an out-of-range error, got {out_of_range:?}"
        );
    }

    #[test]
    fn supported_codes_include_allowed_values() {
        let parsed = caps::parse(crate::monitors::fake::MSI_MP251_CAPS)
            .unwrap_or_else(|error| panic!("fixture capabilities should parse: {error}"));

        let formatted = supported_codes(&parsed);

        assert!(formatted.contains("0x10"));
        assert!(formatted.contains("0x14(0x04 0x05 0x08 0x0B)"));
        assert!(formatted.contains("0x60(0x01 0x11)"));
    }

    /// A DDC backend with one silent screen that records any DDC call.
    struct SilentDdc {
        info: MonitorInfo,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Backend for SilentDdc {
        fn kind(&self) -> BackendKind {
            BackendKind::Ddc
        }

        fn enumerate(&mut self) -> crate::monitors::Result<Vec<MonitorInfo>> {
            Ok(vec![self.info.clone()])
        }

        fn capabilities(
            &mut self,
            _id: &crate::monitors::MonitorId,
        ) -> crate::monitors::Result<Option<String>> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(MonitorError::NoResponse(self.info.id.clone()))
        }

        fn get_vcp(
            &mut self,
            _id: &crate::monitors::MonitorId,
            _code: VcpCode,
        ) -> crate::monitors::Result<VcpValue> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(MonitorError::NoResponse(self.info.id.clone()))
        }

        fn set_vcp(
            &mut self,
            _id: &crate::monitors::MonitorId,
            _code: VcpCode,
            _value: u16,
        ) -> crate::monitors::Result<()> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(MonitorError::NoResponse(self.info.id.clone()))
        }
    }

    #[test]
    fn lists_a_silent_screen_and_refuses_get_and_set_without_talking_to_it() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let info = MonitorInfo {
            id: MonitorId(r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{e6f07b5f}".into()),
            name: "MSI PRO MP251".into(),
            kind: BackendKind::Ddc,
            silent: true,
        };
        let mut backends: Vec<Box<dyn Backend>> = vec![Box::new(SilentDdc {
            info,
            calls: calls.clone(),
        })];

        let output = run(&Command::List, &mut backends)
            .unwrap_or_else(|error| panic!("list should work: {error}"));
        assert!(output.contains("MSI PRO MP251"), "{output}");
        assert!(
            output.contains("DDC/CI: not answering (software dimming in the app)"),
            "{output}"
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);

        let get = execute(
            &Command::Get {
                monitor: "1".into(),
                code: vcp::BRIGHTNESS,
            },
            &mut backends,
            &mut Vec::new(),
        );
        assert!(
            matches!(&get, Err(Error::Silent { name }) if name == "MSI PRO MP251"),
            "expected a clear silent-screen error, got {get:?}"
        );
        assert!(
            get.err()
                .is_some_and(|error| error.to_string().contains("not answering DDC/CI"))
        );

        let set = execute(
            &Command::Set {
                monitor: "1".into(),
                code: vcp::BRIGHTNESS,
                value: 30,
            },
            &mut backends,
            &mut Vec::new(),
        );
        assert!(
            matches!(&set, Err(Error::Silent { .. })),
            "expected a clear silent-screen error, got {set:?}"
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
}
