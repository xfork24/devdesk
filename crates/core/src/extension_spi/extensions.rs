//! Core extension helpers built on top of `devdesk_spi::extensions`.
use crate::{Result, ports::DomainReader};
use devdesk_domain::require;
pub use devdesk_spi::extensions::*;
use devdesk_spi::handler_registry::registered_group_for_resource;
use std::sync::Arc;

/// Supplemental instructions for the author of the frozen independent test recipe.
pub(crate) fn test_authoring_guidance(
    domain: &Arc<dyn DomainReader>,
    project: &str,
) -> Result<Option<(String, String)>> {
    let Some(group) = registered_group_for_resource("authoring_guidance") else {
        return Ok(None);
    };
    let guidance = domain.resource(project, &group, "authoring_guidance", "independent_red")?;
    if let Some((_, content)) = &guidance {
        require(
            !content.trim().is_empty() && content.len() <= 8192,
            "独立测试自检说明为空或超过内容预算",
        )?;
    }
    Ok(guidance)
}
