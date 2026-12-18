//! Service release hooks. Pilot-canary fencing is disabled; concept integer
//! versions govern dependency integrity.
use super::*;

pub(crate) fn snapshot(_w: &Workspace, _project: &str) -> Result<Value> {
    Ok(json!([]))
}

pub(crate) fn preflight(_baseline: &Value, _plan: &Value) -> Result<()> {
    Ok(())
}

pub(crate) fn require_inactive_pilot(
    _w: &Workspace,
    _baseline: &Value,
    _plan: &Value,
) -> Result<()> {
    Ok(())
}

pub(crate) fn open(_w: &Workspace, _job: &Value) -> Result<()> {
    Ok(())
}

pub(super) fn pilot(
    _tx: &Tx<'_>,
    _w: &Workspace,
    _a: &Access,
    _p: &Value,
    _digest: &str,
) -> Result<bool> {
    Ok(false)
}

pub(super) fn readback(_tx: &Tx<'_>, _a: &Access, _r: &Value) -> Result<()> {
    Ok(())
}

pub(super) fn download(_tx: &Tx<'_>, _a: &Access, _r: &Value, _file: &Value) -> Result<()> {
    Ok(())
}

pub(super) fn bind_request(_tx: &Tx<'_>, _a: &Access, _r: &mut Value) -> Result<()> {
    Ok(())
}

pub(crate) fn stop_pilot(_w: &Workspace, _job: &Value) -> Result<()> {
    Ok(())
}

pub(crate) fn first(_w: &Workspace, _job: &Value) -> Result<Option<Value>> {
    Ok(None)
}

pub(crate) fn restore(_w: &Workspace, _job: &Value) -> Result<()> {
    Ok(())
}

pub(super) fn discover(_tx: &Tx<'_>, _a: &Access, _digest: &str) -> Result<()> {
    Ok(())
}

pub(crate) fn discovered(_w: &Workspace, _job: &Value) -> Result<Option<Value>> {
    Ok(None)
}
