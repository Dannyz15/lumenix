//! Tests against the real monitors attached to this PC.
//!
//! They are ignored by default, so CI (which has no monitors) and a plain
//! `cargo test` never touch real hardware. Run them locally on a machine with a
//! monitor that has DDC/CI enabled:
//!
//! ```powershell
//! cargo test -- --ignored
//! ```
//!
//! The writes here only ever send back a value that was just read, so they
//! leave the monitor's settings as they are.

use lumenix::monitors::{Backend, Error, MonitorId, ddc::DdcBackend, vcp};

/// Lets tests use `?` on both backend and assertion errors.
type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Lists the monitors and returns the first one that answers DDC/CI.
fn first_ddc_monitor(backend: &mut DdcBackend) -> Result<MonitorId, Box<dyn std::error::Error>> {
    let monitors = backend.enumerate()?;
    eprintln!("DDC/CI monitors: {monitors:?}");
    let id = monitors
        .into_iter()
        .next()
        .map(|monitor| monitor.id)
        .ok_or("no monitor answered DDC/CI: is DDC/CI enabled in the monitor's menu?")?;
    Ok(id)
}

#[test]
#[ignore = "needs a real monitor that answers DDC/CI"]
fn lists_a_ddc_monitor_with_capabilities() -> TestResult {
    let mut backend = DdcBackend::new();

    let id = first_ddc_monitor(&mut backend)?;
    let caps = backend.capabilities(&id)?;

    assert!(
        caps.is_some_and(|caps| !caps.is_empty()),
        "the monitor sent no capabilities string"
    );
    Ok(())
}

#[test]
#[ignore = "needs a real monitor that answers DDC/CI"]
fn writing_back_brightness_keeps_the_setting() -> TestResult {
    let mut backend = DdcBackend::new();
    let id = first_ddc_monitor(&mut backend)?;

    let before = backend.get_brightness(&id)?;
    // Exactly the value that was just read, so the setting cannot change.
    backend.set_brightness(&id, before.current)?;
    let after = backend.get_brightness(&id)?;

    assert_eq!(after, before);
    Ok(())
}

#[test]
#[ignore = "needs a real monitor that answers DDC/CI"]
fn factory_reset_is_refused() -> TestResult {
    let mut backend = DdcBackend::new();
    let id = first_ddc_monitor(&mut backend)?;

    assert!(matches!(
        backend.set_vcp(&id, vcp::FACTORY_RESET, 1),
        Err(Error::Refused(_))
    ));
    Ok(())
}
