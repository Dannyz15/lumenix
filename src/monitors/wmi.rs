//! Laptop panel backend (WMI `root\wmi`: `WmiMonitorBrightness` /
//! `WmiMonitorBrightnessMethods.WmiSetBrightness`).
//!
//! Internal laptop panels don't speak DDC/CI; Windows exposes their brightness
//! through WMI instead. Brightness only, no other VCP codes.
//!
//! Implemented in milestone 1 (see the GitHub issue "M1: WMI laptop backend").

use super::{Backend, BackendKind, Error, MonitorId, MonitorInfo, Result, VcpCode, VcpValue};

/// WMI backend for laptop panels. Not implemented yet: every call returns
/// [`Error::NotImplemented`] and no monitors are listed.
#[derive(Debug, Default)]
pub struct WmiBackend;

impl WmiBackend {
    pub fn new() -> Self {
        Self
    }
}

impl Backend for WmiBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Laptop
    }

    fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
        Ok(Vec::new())
    }

    fn capabilities(&mut self, _id: &MonitorId) -> Result<Option<String>> {
        // Laptop panels have no MCCS capabilities string.
        Ok(None)
    }

    fn get_vcp(&mut self, _id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
        Err(Error::Unsupported(code))
    }

    fn set_vcp(&mut self, _id: &MonitorId, code: VcpCode, _value: u16) -> Result<()> {
        Err(Error::Unsupported(code))
    }

    fn get_brightness(&mut self, _id: &MonitorId) -> Result<VcpValue> {
        Err(Error::NotImplemented("WMI laptop backend (milestone 1)"))
    }

    fn set_brightness(&mut self, _id: &MonitorId, _value: u16) -> Result<()> {
        Err(Error::NotImplemented("WMI laptop backend (milestone 1)"))
    }
}
