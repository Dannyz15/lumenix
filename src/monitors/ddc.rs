//! DDC/CI backend (Windows `dxva2` high-level monitor configuration API).
//!
//! Controls external monitors over DDC/CI: enumerate physical monitors with
//! `EnumDisplayMonitors` + `GetPhysicalMonitorsFromHMONITOR`, read the
//! capabilities string, and get/set VCP codes with
//! `GetVCPFeatureAndVCPFeatureReply` / `SetVCPFeature`.
//!
//! Implemented in milestone 1 (see the GitHub issue "M1: DDC/CI backend").

use super::{Backend, BackendKind, Error, MonitorId, MonitorInfo, Result, VcpCode, VcpValue};

/// DDC/CI backend. Not implemented yet: every call returns
/// [`Error::NotImplemented`] and no monitors are listed.
#[derive(Debug, Default)]
pub struct DdcBackend;

impl DdcBackend {
    pub fn new() -> Self {
        Self
    }
}

impl Backend for DdcBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Ddc
    }

    fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
        Ok(Vec::new())
    }

    fn capabilities(&mut self, _id: &MonitorId) -> Result<Option<String>> {
        Err(Error::NotImplemented("DDC/CI backend (milestone 1)"))
    }

    fn get_vcp(&mut self, _id: &MonitorId, _code: VcpCode) -> Result<VcpValue> {
        Err(Error::NotImplemented("DDC/CI backend (milestone 1)"))
    }

    fn set_vcp(&mut self, _id: &MonitorId, _code: VcpCode, _value: u16) -> Result<()> {
        Err(Error::NotImplemented("DDC/CI backend (milestone 1)"))
    }
}
