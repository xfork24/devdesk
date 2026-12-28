//! Background maintenance is independent for each owner. Never short-circuit
//! cleanup because an unrelated owner is unavailable. Keep the first error
//! intact so the scheduler can apply its original retry policy.
use super::{EngineExtension, registered_engine_extensions};
use crate::{Engine, Result};

pub(super) fn visit_all<T>(
    owners: impl IntoIterator<Item = T>,
    mut visit: impl FnMut(T) -> Result<()>,
) -> Result<()> {
    let mut failure = None;
    for owner in owners {
        if let Err(error) = visit(owner) {
            failure.get_or_insert(error);
        }
    }
    failure.map_or(Ok(()), Err)
}

fn active(
    engine: &Engine,
    run: impl Fn(&dyn EngineExtension, &Engine) -> Result<()>,
) -> Result<()> {
    visit_all(registered_engine_extensions(), |ext| {
        if ext.background_enabled(engine)? {
            run(ext.as_ref(), engine)?;
        }
        Ok(())
    })
}

pub fn tick_engine_extensions(engine: &Engine) -> Result<()> {
    active(engine, |ext, engine| ext.tick_resources(engine))
}

pub fn prepare_engine_extensions(engine: &Engine) -> Result<()> {
    active(engine, |ext, engine| ext.prepare_resources(engine))
}

// An owner with retained work cannot be found solely from the current package.
pub fn stop_engine_extensions(engine: &Engine) -> Result<()> {
    visit_all(registered_engine_extensions(), |ext| {
        ext.stop_owned_resources(engine)
    })
}

pub fn drive_engine_platform_cleanup(engine: &Engine) -> Result<()> {
    visit_all(registered_engine_extensions(), |ext| {
        ext.drive_platform_cleanup(engine)
    })
}
