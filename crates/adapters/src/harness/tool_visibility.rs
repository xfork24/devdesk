//! Which native tools a frozen permission leaves an Agent, in one derivation for
//! every Harness. Where the pinned version can drop a tool from the model's list
//! the launch configuration does so; the rest is named in the first-turn context
//! together with what to use instead. The policies in `permissions/backends`
//! still decide each call.
use super::*;

/// What a call needs from the frozen permission.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Need {
    Read,
    Write,
    Shell,
    /// Web access, sub-agents, planning lists and other provider extras.
    Extra,
}
use Need::{Extra, Read, Shell, Write};

/// Tool names of the versions pinned in `permissions/backends/manifest.json`.
fn native(provider: HarnessProvider) -> &'static [(&'static str, Need)] {
    match provider {
        HarnessProvider::Codex => &[
            ("shell", Shell),
            ("apply_patch", Write),
            ("web_search", Extra),
        ],
        HarnessProvider::Dsh => &[
            ("read", Read),
            ("read_image", Read),
            ("glob", Read),
            ("grep", Read),
            ("write", Write),
            ("edit", Write),
            ("bash", Shell),
            ("ask_user_question", Extra),
            ("web_search", Extra),
            ("web_fetch", Extra),
            ("subagent", Extra),
            ("subagent_fork", Extra),
            ("list_subagent_models", Extra),
            ("send_message", Extra),
            ("interrupt_agent", Extra),
            ("list_agents", Extra),
            ("workflow", Extra),
            ("skill", Extra),
            ("todo_write", Extra),
            ("create_goal", Extra),
            ("get_goal", Extra),
            ("update_goal", Extra),
            ("job_list", Extra),
            ("job_output", Extra),
            ("job_kill", Extra),
            ("schedule_create", Extra),
            ("schedule_edit", Extra),
            ("schedule_list", Extra),
            ("schedule_view", Extra),
            ("present", Extra),
            ("working_directory", Extra),
            ("plugin_manager", Extra),
            ("exit_plan_mode", Extra),
        ],
        // Its `find` downloads a program the image does not carry, so it is not offered.
        HarnessProvider::Pi => &[
            ("read", Read),
            ("ls", Read),
            ("grep", Read),
            ("bash", Shell),
            ("edit", Write),
            ("write", Write),
        ],
        HarnessProvider::Opencode => &[
            ("read", Read),
            ("glob", Read),
            ("grep", Read),
            ("write", Write),
            ("edit", Write),
            ("patch", Extra),
            ("shell", Shell),
            ("webfetch", Extra),
            ("websearch", Extra),
            ("subagent", Extra),
            ("skill", Extra),
            ("todowrite", Extra),
            ("question", Extra),
            ("generate_image", Extra),
            ("generate_video", Extra),
            ("execute", Extra),
        ],
        HarnessProvider::Mcode => &[
            ("read", Read),
            ("glob", Read),
            ("grep", Read),
            ("write", Write),
            ("edit", Write),
            ("bash", Shell),
            ("web_fetch", Extra),
            ("web_search", Extra),
            ("todowrite", Extra),
            ("skill", Extra),
            ("agent", Extra),
        ],
        HarnessProvider::Zcode => &[
            ("Read", Read),
            ("Glob", Read),
            ("Grep", Read),
            ("LS", Read),
            ("Write", Write),
            ("Edit", Write),
            ("MultiEdit", Write),
            ("Bash", Shell),
            ("Shell", Shell),
            ("NotebookEdit", Extra),
            ("Agent", Extra),
            ("WebFetch", Extra),
            ("WebSearch", Extra),
            ("TodoWrite", Extra),
            ("Skill", Extra),
            ("AskUserQuestion", Extra),
        ],
        // `--tools` names what the CLI registers, so nothing else can appear.
        HarnessProvider::ClaudeCode => &[
            ("Read", Read),
            ("Glob", Read),
            ("Grep", Read),
            ("Edit", Write),
            ("Write", Write),
            ("Bash", Shell),
            ("WebSearch", Extra),
        ],
    }
}

/// Whether the Harness itself has a tool of this name.
pub(super) fn is_native(provider: HarnessProvider, name: &str) -> bool {
    native(provider).iter().any(|(tool, _)| *tool == name)
}

/// The DSH profile rows that register each tool. `tool-fs` is absent: it has a
/// switch per tool. A tool without a row can only be named in the context.
const DSH_ROWS: &[(&str, &[&str])] = &[
    ("tool-bash", &["bash"]),
    ("tool-fs-search", &["glob", "grep"]),
    ("tool-ask-user", &["ask_user_question"]),
    ("tool-web", &["web_search", "web_fetch"]),
    ("tool-subagent", &["subagent", "list_subagent_models"]),
    ("tool-subagent-fork", &["subagent_fork"]),
    (
        "tool-subagent-control",
        &["send_message", "interrupt_agent", "list_agents"],
    ),
    ("tool-workflow", &["workflow"]),
    ("tool-skill", &["skill"]),
    ("tool-todo", &["todo_write"]),
    ("tool-goal", &["create_goal", "get_goal", "update_goal"]),
    ("tool-jobs", &["job_list", "job_output", "job_kill"]),
    (
        "tool-schedule",
        &[
            "schedule_create",
            "schedule_edit",
            "schedule_list",
            "schedule_view",
        ],
    ),
    ("present", &["present"]),
    ("tool-working-directory", &["working_directory"]),
    ("tool-plugin-manager", &["plugin_manager"]),
];

fn full(p: &ExecutionPermissions) -> bool {
    [&p.harness.policy, &p.sandbox.policy]
        .iter()
        .all(|layer| layer.filesystem == FilesystemPermission::FullAccess)
}

fn read_only(p: &ExecutionPermissions) -> bool {
    [&p.harness.policy, &p.sandbox.policy]
        .iter()
        .any(|layer| layer.filesystem == FilesystemPermission::ReadOnly)
}

/// The same answer the provider's policy gives when the tool is called on a
/// path inside the granted scope.
fn permits(provider: HarnessProvider, p: &ExecutionPermissions, name: &str, need: Need) -> bool {
    let native_sandbox = matches!(provider, HarnessProvider::Codex | HarnessProvider::Dsh);
    if let ToolPermission::Restricted { allow, deny } = &p.harness.policy.tools {
        let named = |list: &[String]| {
            list.iter().any(|entry| {
                entry == name
                    || ((provider.traits().tool_transport == ToolTransport::HostMcp
                        || provider == HarnessProvider::ClaudeCode)
                        && entry.eq_ignore_ascii_case(name))
            })
        };
        if !named(allow) || named(deny) {
            return false;
        }
    }
    let offline = p.harness.policy.network == NetworkPermission::Disabled;
    if provider == HarnessProvider::Dsh && offline {
        return ["bash", "ask_user_question"].contains(&name);
    }
    match need {
        Read => true,
        Write if read_only(p) => false,
        Write if provider == HarnessProvider::Pi => !p.scope.writable_paths.is_empty(),
        Write => full(p) || !p.scope.writable_paths.is_empty(),
        // The provider's own sandbox confines commands to the granted paths.
        Shell if native_sandbox => true,
        Shell => full(p) && p.isolation.credential_boundary == "container-trust",
        Extra if provider == HarnessProvider::Codex => !(offline && name == "web_search"),
        // Runs on the provider's side of the model connection.
        Extra if provider == HarnessProvider::ClaudeCode => name == "WebSearch",
        Extra => native_sandbox,
    }
}

/// The native tools of one session, split by what the frozen permission allows.
pub(super) struct ToolView {
    provider: HarnessProvider,
    pub allowed: Vec<&'static str>,
    refused: Vec<(&'static str, Need)>,
}

pub(super) fn derive(provider: HarnessProvider, p: &ExecutionPermissions) -> ToolView {
    let (allowed, refused): (Vec<_>, Vec<_>) = native(provider)
        .iter()
        .copied()
        .partition(|(name, need)| permits(provider, p, name, *need));
    ToolView {
        provider,
        allowed: allowed.into_iter().map(|(name, _)| name).collect(),
        refused,
    }
}

impl ToolView {
    fn allows(&self, name: &str) -> bool {
        self.allowed.contains(&name)
    }

    fn is_refused(&self, name: &str) -> bool {
        self.refused.iter().any(|(refused, _)| *refused == name)
    }

    pub(super) fn allows_shell(&self) -> bool {
        native(self.provider)
            .iter()
            .any(|(name, need)| *need == Shell && self.allows(name))
    }

    /// Whether the launch configuration below removes a refused tool from the
    /// list the model receives.
    fn hidden(&self, name: &str) -> bool {
        match self.provider {
            HarnessProvider::Pi => true,
            // `patch` is governed by the same action as `edit`, and hiding the
            // script tool would publish every tool it wraps.
            HarnessProvider::Opencode => match name {
                "execute" => false,
                "patch" => !self.allows("edit") && !self.allows("write"),
                _ => true,
            },
            HarnessProvider::Dsh => {
                ["read", "read_image", "write", "edit"].contains(&name)
                    || DSH_ROWS.iter().any(|(_, tools)| {
                        tools.contains(&name) && tools.iter().all(|tool| self.is_refused(tool))
                    })
            }
            HarnessProvider::Codex => name == "web_search",
            // The bridge passes the refused names as the session's `toolDenylist`.
            HarnessProvider::Zcode | HarnessProvider::ClaudeCode => true,
            // The pinned ACP server has no such option.
            HarnessProvider::Mcode => false,
        }
    }

    /// Pi: an explicit allow list replaces its default, which has no `ls` and `grep`.
    pub(super) fn pi_arguments(&self, bridged: &[Value]) -> Vec<String> {
        let names: Vec<&str> = self
            .allowed
            .iter()
            .copied()
            .chain(bridged.iter().filter_map(|tool| tool["name"].as_str()))
            .collect();
        if names.is_empty() {
            vec!["--no-tools".into()]
        } else {
            vec!["--tools".into(), names.join(",")]
        }
    }

    /// OpenCode: a tool whose action is denied for every resource is not sent.
    pub(super) fn opencode_permissions(&self) -> Value {
        let actions: std::collections::BTreeSet<&str> = self
            .refused
            .iter()
            .filter(|(name, _)| self.hidden(name))
            .map(|(name, _)| match *name {
                "write" | "edit" | "patch" => "edit",
                other => other,
            })
            .collect();
        actions
            .into_iter()
            .map(|action| json!({"action":action,"resource":"*","effect":"deny"}))
            .collect()
    }

    /// DSH: switch file tools one by one and drop the rows whose tools are all refused.
    pub(super) fn dsh_rows(&self) -> String {
        let mut patch = String::new();
        if ["read", "read_image", "write", "edit"]
            .iter()
            .any(|name| self.is_refused(name))
        {
            patch.push_str(&format!(
                "- id: tool-fs\n  config:\n    read: {}\n    readImage: {}\n    write: {}\n    edit: {}\n    applyPatch: false\n",
                self.allows("read"),
                self.allows("read_image"),
                self.allows("write"),
                self.allows("edit"),
            ));
        }
        for (row, tools) in DSH_ROWS {
            if tools.iter().all(|tool| self.is_refused(tool)) {
                patch.push_str(&format!("- id: {row}\n  disabled: true\n"));
            }
        }
        patch
    }

    /// ZCode: `disallowedTools` refuses a call before it reaches the frozen policy.
    /// The same names form the session's `toolDenylist`, which hides them.
    pub(super) fn zcode_permission(&self) -> Value {
        let mut permission = json!({
            "mode": "build",
            "allowedTools": self.allowed,
            // The old name of `Agent`; the pinned version still accepts it.
            "disallowedTools": ["Task"],
        });
        if let Some(list) = permission["disallowedTools"].as_array_mut() {
            list.extend(self.refused.iter().map(|(name, _)| json!(name)));
        }
        permission
    }

    /// The statement the Agent reads: what it has, and which tools it may still
    /// see but must not call, with the way to do that work instead.
    pub(super) fn describe(&self, p: &ExecutionPermissions, bridged: &[Value]) -> Value {
        let search = ["read", "Read", "shell", "bash", "Bash"]
            .into_iter()
            .find(|name| self.allows(name))
            .unwrap_or("the supplied inputs");
        let unavailable: serde_json::Map<String, Value> = self
            .refused
            .iter()
            .filter(|(name, _)| !self.hidden(name))
            .map(|(name, need)| {
                let instead = match need {
                    Write => {
                        "This session changes no files. Put the content into your declared output."
                            .to_owned()
                    }
                    Shell => format!("Use {search} and the platform tools."),
                    Read => "Use the supplied inputs and the platform tools.".to_owned(),
                    Extra if *name == "patch" && self.allows("edit") => {
                        "Use edit or write inside the writable paths.".to_owned()
                    }
                    Extra => {
                        "Do this work yourself with the available and platform tools.".to_owned()
                    }
                };
                ((*name).to_owned(), json!(instead))
            })
            .collect();
        let writes = native(self.provider)
            .iter()
            .any(|(name, need)| *need == Write && self.allows(name));
        let mut view = json!({
            "available_native_tools":self.allowed,
            "platform_tools":bridged.iter().filter_map(|tool| tool["name"].as_str()).collect::<Vec<_>>(),
            "writable_paths":if writes {json!(p.scope.writable_paths)} else {json!([])},
        });
        if !unavailable.is_empty() {
            view["unavailable_native_tools"] = json!(unavailable);
            view["rule"] = json!(
                "Your tool list may still show the unavailable ones. The frozen permission refuses every call to them, whatever the arguments, so do not try them."
            );
        }
        if self.allows_shell() && !writes {
            view["shell_scope"] = json!(
                "Commands run in a read-only sandbox. Creating or changing any file fails, also under /tmp."
            );
        }
        view
    }
}

#[cfg(test)]
#[path = "tool_visibility_tests.rs"]
mod tests;
