//! Agent-level choice of personal improvement protocol. Asset grants remain project-owned.
use crate::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentRsi {
    #[default]
    Inherit,
    Custom {
        #[serde(default)]
        runtime: RsiRuntime,
    },
    Disabled,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RsiRuntime {
    #[default]
    #[serde(rename = "self")]
    Own,
    #[serde(rename = "delegate")]
    Delegate,
}

pub fn agent_rsi(data: &Value, refs: &References) -> Result<AgentRsi> {
    require(
        data.as_object()
            .is_some_and(|o| o.keys().all(|k| k == "rsi")),
        "Agent data 只允许 rsi，引用属于信封根级",
    )?;
    let mode: AgentRsi = match data.get("rsi") {
        None => AgentRsi::Inherit,
        Some(value) => {
            let mode = serde_json::from_value(value.clone())
                .map_err(|e| err("invalid_source", format!("Agent.data.rsi: {e}")))?;
            // Serde's internally tagged unit variants accept unused fields.
            require(
                matches!(mode, AgentRsi::Custom { .. })
                    || value.as_object().is_some_and(|v| v.len() == 1),
                "仅 custom 允许指定 RSI 运行组合",
            )?;
            mode
        }
    };
    require(
        matches!(mode, AgentRsi::Custom { .. }) == refs.contains_key("rsi_agent_ref"),
        "仅 custom 模式需要根级 rsi_agent_ref",
    )?;
    Ok(mode)
}

impl ProjectState {
    /// One hop only. A business composition keeps its own capability and permissions.
    pub fn validate_agent_rsi(
        &self,
        data: &Value,
        refs: &References,
        scope: &Scope,
    ) -> Result<AgentRsi> {
        let mode = agent_rsi(data, refs)?;
        if matches!(mode, AgentRsi::Custom { .. }) {
            let id = reference_id(refs, "rsi_agent_ref")?;
            let agent = self.configuration(&id)?;
            require(
                agent.r#type == "agent"
                    && agent.scope.visible_from(scope)
                    && agent.refs.get("role_ref") == refs.get("role_ref")
                    && agent_rsi(&agent.data, &agent.refs)? == AgentRsi::Inherit,
                format!("rsi_agent_ref -> {id}: 需要可见的同岗 Agent，禁止关闭、循环或多层委托"),
            )?;
            let cap_id = reference_id(&agent.refs, "capability_ref")?;
            let cap = self.configuration(&cap_id)?;
            require(
                cap.r#type == "capability"
                    && cap.scope.visible_from(&agent.scope)
                    && improvement_capability(&cap.data)?
                        .is_some_and(|v| v.targets.contains(&ImprovementAsset::Skill)),
                format!("rsi_agent_ref -> {id} -> {cap_id}: 需要支持 Skill 的改进 Capability"),
            )?;
            self.resolve_agent(&id)?;
        }
        Ok(mode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strict_agent_protocol_preserves_legacy_and_rejects_ambiguous_delegation() {
        let refs: References =
            serde_json::from_value(json!({"role_ref":"r:1","capability_ref":"c:1"})).unwrap();
        assert_eq!(agent_rsi(&json!({}), &refs).unwrap(), AgentRsi::Inherit);
        for data in [
            json!({"rsi":null}),
            json!({"rsi":{"mode":"custom"}}),
            json!({"runtime":"delegate"}),
            json!({"rsi":{"mode":"disabled","runtime":"self"}}),
            json!({"rsi":{"mode":"inherit","foo":0}}),
        ] {
            assert!(validate_source_data("agent", &refs, &data).is_err());
        }
        let mut with = refs.clone();
        with.insert("rsi_agent_ref".into(), json!("special:3"));
        assert!(validate_source_data("agent", &with, &json!({})).is_err());
        let custom = json!({"rsi":{"mode":"custom"}});
        assert_eq!(
            agent_rsi(&custom, &with).unwrap(),
            AgentRsi::Custom {
                runtime: RsiRuntime::Own
            }
        );
        with.insert("rsi_agent_ref".into(), json!("special"));
        assert!(validate_source_data("agent", &with, &custom).is_err());
    }
}
