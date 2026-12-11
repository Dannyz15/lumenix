//! Background worker thread.
//!
//! All monitor I/O (DDC/CI, WMI, USB HID) is slow, so it runs on one worker
//! thread that owns the backends. The UI sends commands over a channel and
//! receives results back; it never calls a backend directly.
//!
//! Planned responsibilities (milestone 1, see the GitHub issue "M1: worker thread"):
//! - own every [`crate::monitors::Backend`] and the monitor list,
//! - coalesce rapid slider updates (latest value wins, ~50 ms spacing for DDC),
//! - retry transient DDC/CI failures,
//! - report every read-back value and error to the UI.
