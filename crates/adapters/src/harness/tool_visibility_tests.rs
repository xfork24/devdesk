use super::*;
use FilesystemPermission::{FullAccess, ReadOnly};

fn permissions(
    provider: HarnessProvider,
    filesystem: FilesystemPermission,
    writable: &[&str],
    tools: ToolPermission,
    network: NetworkPermission,
) -> ExecutionPermissions {
    let layer = |filesystem, tools, network| ResolvedPermission {
        reference: PermissionRef {
            revision_id: "fixture".into(),
        },
        policy: PermissionPolicy {
            filesystem,
            network,
            tools,
        },
        sources: vec![],
    };
    crate::permissions::compile_resolved_permissions(
        provider,
        ExecutionScope {
            work_type: WorkType::Workflow,
            writable_paths: writable.iter().map(|p| (*p).to_owned()).collect(),
            read_only_paths: vec![],
        },
        layer(filesystem, tools, network),
        layer(
            FullAccess,
            ToolPermission::AllAvailable,
            NetworkPermission::Enabled,
        ),
        ApprovalPolicy::Never,
    )
    .unwrap()
}

fn scoped() -> FilesystemPermission {
    FilesystemPermission::Scoped {
        rules: vec![
            PathPermission {
                path: "/".into(),
                access: FileAccess::Read,
            },
            PathPermission {
                path: "/work/src".into(),
                access: FileAccess::ReadWrite,
            },
        ],
    }
}

fn plain(provider: HarnessProvider, mode: &str) -> ExecutionPermissions {
    let (filesystem, writable): (_, &[&str]) = match mode {
        "read_only" => (ReadOnly, &[]),
        "scoped_write" => (scoped(), &["src"]),
        "full" => (FullAccess, &["."]),
        _ => unreachable!(),
    };
    permissions(
        provider,
        filesystem,
        writable,
        ToolPermission::AllAvailable,
        NetworkPermission::Enabled,
    )
}

fn unavailable(view: &ToolView, p: &ExecutionPermissions) -> Vec<String> {
    view.describe(p, &[])["unavailable_native_tools"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, _)| name.clone())
        .collect()
}

/// Per Harness and mode: the tools left, the launch configuration that carries
/// them, and the tools only the context can take away.
#[test]
fn every_harness_shows_what_the_frozen_permission_allows() {
    let bridged = [json!({"name":"devdesk_spec_lint"})];
    let read = ["read", "glob", "grep"];
    for (mode, writes, shell) in [
        ("read_only", false, false),
        ("scoped_write", true, false),
        ("full", true, true),
    ] {
        let p = plain(HarnessProvider::Pi, mode);
        let view = derive(HarnessProvider::Pi, &p);
        let expected = match mode {
            "read_only" => "read,ls,grep,devdesk_spec_lint",
            "scoped_write" => "read,ls,grep,edit,write,devdesk_spec_lint",
            _ => "read,ls,grep,bash,edit,write,devdesk_spec_lint",
        };
        assert_eq!(view.pi_arguments(&bridged), ["--tools", expected], "{mode}");
        assert!(unavailable(&view, &p).is_empty());

        let p = plain(HarnessProvider::Opencode, mode);
        let view = derive(HarnessProvider::Opencode, &p);
        let denied: Vec<String> = view
            .opencode_permissions()
            .as_array()
            .unwrap()
            .iter()
            .map(|rule| {
                assert_eq!(
                    (&rule["resource"], &rule["effect"]),
                    (&json!("*"), &json!("deny"))
                );
                rule["action"].as_str().unwrap().to_owned()
            })
            .collect();
        assert!(read.iter().all(|name| view.allowed.contains(name)));
        assert_eq!(denied.contains(&"edit".into()), !writes, "{mode}");
        assert_eq!(denied.contains(&"shell".into()), !shell, "{mode}");
        assert!(denied.contains(&"webfetch".into()) && denied.contains(&"subagent".into()));
        assert!(!denied.iter().any(|action| read.contains(&action.as_str())));
        // The script tool stays in the list, and so does patch beside edit.
        assert_eq!(
            unavailable(&view, &p),
            if writes {
                vec!["execute", "patch"]
            } else {
                vec!["execute"]
            }
        );

        let p = plain(HarnessProvider::Dsh, mode);
        let view = derive(HarnessProvider::Dsh, &p);
        let rows = view.dsh_rows();
        if writes {
            assert_eq!(rows, "", "{mode}");
        } else {
            assert_eq!(
                rows,
                "- id: tool-fs\n  config:\n    read: true\n    readImage: true\n    write: false\n    edit: false\n    applyPatch: false\n"
            );
        }
        // Its commands run in the provider's own sandbox in every mode.
        assert!(view.allows_shell() && unavailable(&view, &p).is_empty());

        let p = plain(HarnessProvider::Zcode, mode);
        let view = derive(HarnessProvider::Zcode, &p);
        let config = view.zcode_permission();
        let mut allowed = vec!["Read", "Glob", "Grep", "LS"];
        if writes {
            allowed.extend(["Write", "Edit", "MultiEdit"]);
        }
        if shell {
            allowed.extend(["Bash", "Shell"]);
        }
        assert_eq!(config["allowedTools"], json!(allowed), "{mode}");
        let refused: Vec<String> =
            serde_json::from_value(config["disallowedTools"].clone()).unwrap();
        assert_eq!(refused.contains(&"Bash".into()), !shell);
        assert_eq!(refused.contains(&"Write".into()), !writes);
        assert!(refused.contains(&"Agent".into()) && refused.contains(&"Task".into()));
        assert!(
            unavailable(&view, &p).is_empty(),
            "hidden, so not named: {mode}"
        );

        let p = plain(HarnessProvider::Mcode, mode);
        let view = derive(HarnessProvider::Mcode, &p);
        let named = unavailable(&view, &p);
        assert_eq!(named.contains(&"write".into()), !writes, "{mode}");
        assert_eq!(named.contains(&"bash".into()), !shell, "{mode}");
        assert!(named.contains(&"web_fetch".into()));

        let p = plain(HarnessProvider::Codex, mode);
        let view = derive(HarnessProvider::Codex, &p);
        let expected: Vec<String> = if writes {
            vec![]
        } else {
            vec!["apply_patch".into()]
        };
        assert_eq!(unavailable(&view, &p), expected, "{mode}");
        assert!(view.allows_shell());
        assert_eq!(view.describe(&p, &[])["shell_scope"].is_string(), !writes);
    }
}

#[test]
fn named_grants_and_offline_tools_narrow_the_same_way() {
    let only = |allow: &[&str], deny: &[&str]| ToolPermission::Restricted {
        allow: allow.iter().map(|s| (*s).to_owned()).collect(),
        deny: deny.iter().map(|s| (*s).to_owned()).collect(),
    };
    let restricted = |provider, tools| {
        let p = permissions(provider, ReadOnly, &[], tools, NetworkPermission::Enabled);
        derive(provider, &p)
    };
    let pi = restricted(HarnessProvider::Pi, only(&["read"], &["read"]));
    assert_eq!(pi.pi_arguments(&[]), ["--no-tools"]);
    assert_eq!(
        pi.pi_arguments(&[json!({"name":"devdesk_spec_lint"})]),
        ["--tools", "devdesk_spec_lint"]
    );
    let zcode = restricted(HarnessProvider::Zcode, only(&["read"], &[]));
    assert_eq!(zcode.zcode_permission()["allowedTools"], json!(["Read"]));
    let dsh = restricted(HarnessProvider::Dsh, only(&["read", "glob"], &[]));
    let rows = dsh.dsh_rows();
    assert!(rows.contains("- id: tool-bash\n  disabled: true\n"));
    assert!(rows.contains("readImage: false"));
    // One row registers both searches, so the refused one is named instead.
    assert!(!rows.contains("tool-fs-search"));
    assert!(!dsh.hidden("grep"));

    let p = permissions(
        HarnessProvider::Dsh,
        ReadOnly,
        &[],
        only(&["bash", "ask_user_question"], &[]),
        NetworkPermission::Disabled,
    );
    let offline = derive(HarnessProvider::Dsh, &p);
    assert_eq!(offline.allowed, ["bash", "ask_user_question"]);
    assert_eq!(unavailable(&offline, &p), ["exit_plan_mode"]);
}

/// The table answers as the shipped policy scripts do. A tool the script would
/// let through on a granted path is allowed here, and no other.
#[test]
fn the_derivation_agrees_with_the_shipped_call_policies() {
    for (provider, script) in [
        (HarnessProvider::Opencode, "acp/tool-policy.mjs"),
        (HarnessProvider::Mcode, "acp/tool-policy.mjs"),
        (HarnessProvider::Zcode, "zcode/tool-policy.mjs"),
    ] {
        let module = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../permissions/backends")
            .join(script);
        for mode in ["read_only", "scoped_write", "full"] {
            let p = plain(provider, mode);
            let view = derive(provider, &p);
            for (name, _) in native(provider) {
                let output = std::process::Command::new("node")
                    .args([
                        "--input-type=module",
                        "-e",
                        "const {permitted}=await import(process.argv[1]);const p=JSON.parse(process.argv[2]);process.stdout.write(String(permitted(p,process.argv[3],{path:'/work/src/a',command:'x'})))",
                    ])
                    .arg(format!("file://{}", module.display()))
                    .arg(serde_json::to_string(&p).unwrap())
                    .arg(name)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert_eq!(
                    String::from_utf8_lossy(&output.stdout),
                    view.allows(name).to_string(),
                    "{provider:?} {mode} {name}"
                );
            }
        }
    }
}

/// Every role is told where the domain SDK is mounted, so every guard lets it
/// be read, and nothing beside it. A reviewer was once refused that very path.
#[test]
fn every_guard_lets_the_announced_sdk_be_read_and_never_written() {
    use crate::harness::toolchain::TOOLCHAIN_ROOT;
    let backends = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../permissions/backends");
    let pi = fs::read_to_string(backends.join("pi/tool-policy.js")).unwrap();
    assert!(pi.contains(&format!("'{TOOLCHAIN_ROOT}'")));
    let schema = format!("{TOOLCHAIN_ROOT}/schemas/domain-package.schema.json");
    let beside = "/opt/devdesk/zcode-cli/zcode";
    for (provider, script) in [
        (HarnessProvider::Opencode, "acp/tool-policy.mjs"),
        (HarnessProvider::Zcode, "zcode/tool-policy.mjs"),
    ] {
        for mode in ["read_only", "full"] {
            let p = plain(provider, mode);
            let output = std::process::Command::new("node")
                .args([
                    "--input-type=module",
                    "-e",
                    "const {permitted}=await import(process.argv[1]);const p=JSON.parse(process.argv[2]);process.stdout.write(JSON.stringify([['read',process.argv[3]],['grep',process.argv[3]],['write',process.argv[3]],['read',process.argv[4]]].map(([tool,path])=>permitted(p,tool,{path}))))",
                ])
                .arg(format!("file://{}", backends.join(script).display()))
                .arg(serde_json::to_string(&p).unwrap())
                .args([schema.as_str(), beside])
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8_lossy(&output.stdout),
                "[true,true,false,false]",
                "{provider:?} {mode} {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

/// Pi's own policy script answers for its two directory tools as it does for `read`: a
/// path outside the granted roots is refused, however it is spelled or linked.
#[test]
fn the_pi_policy_lists_and_searches_only_what_may_be_read() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let backend = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../permissions/backends/pi");
    // The container paths, moved into this directory.
    let script = fs::read_to_string(backend.join("tool-policy.js"))
        .unwrap()
        .replace(
            "/usr/local/lib/node_modules/@earendil-works/pi-coding-agent/dist/core/tools/path-utils.js",
            "./path-utils.mjs",
        )
        .replace("'/run/devdesk", &format!("'{}/run", root.display()))
        .replace("'/work'", &format!("'{}/work'", root.display()))
        .replace("'/skills'", &format!("'{}/skills'", root.display()));
    fs::write(root.join("policy.mjs"), script).unwrap();
    fs::write(
        root.join("path-utils.mjs"),
        "import {resolve} from 'node:path';\nexport const resolveToCwd=(path,cwd)=>resolve(cwd,path);\nexport const resolveReadPath=resolveToCwd;\n",
    )
    .unwrap();
    for folder in ["run", "work/src", "skills", "secret"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    std::os::unix::fs::symlink(root.join("secret"), root.join("work/linked")).unwrap();
    fs::write(root.join("run/dynamic-tools.json"), "[]").unwrap();
    let decide = |p: &ExecutionPermissions, calls: Value| -> Value {
        fs::write(
            root.join("run/permission"),
            serde_json::to_string(p).unwrap(),
        )
        .unwrap();
        let output = std::process::Command::new("node")
            .args([
                "--input-type=module",
                "-e",
                "const {default:load}=await import(process.argv[1]);let hook;load({on:(name,call)=>{if(name==='tool_call')hook=call},registerTool(){}});const said=[];for(const [toolName,input] of JSON.parse(process.argv[3]))said.push(!(await hook({toolName,input},{cwd:process.argv[2],ui:{select:async()=>'Reject'}}))?.block);process.stdout.write(JSON.stringify(said))",
            ])
            .arg(format!("file://{}/policy.mjs", root.display()))
            .arg(root.join("work"))
            .arg(calls.to_string())
            .output()
            .unwrap();
        serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)))
    };
    let outside = root.join("secret");
    for mode in ["read_only", "full"] {
        let p = plain(HarnessProvider::Pi, mode);
        for tool in ["ls", "grep"] {
            let granted = json!([
                [tool, {}], [tool, {"path":""}], [tool, {"path":"src"}], [tool, {"path":root.join("skills")}]
            ]);
            assert_eq!(
                decide(&p, granted),
                json!([true, true, true, true]),
                "{mode} {tool}"
            );
            let refused = json!([
                [tool, {"path":outside}], [tool, {"path":"../secret"}], [tool, {"path":"linked"}],
                [tool, {"path":["src"]}], [tool, {"path":"/"}]
            ]);
            assert_eq!(
                decide(&p, refused),
                json!([false, false, false, false, false]),
                "{mode} {tool}"
            );
        }
        // `find` would fetch its program from the network, and `read` still needs a path.
        assert_eq!(
            decide(&p, json!([["find", {"path":"src"}], ["read", {}]])),
            json!([false, false])
        );
    }
    let named = permissions(
        HarnessProvider::Pi,
        ReadOnly,
        &[],
        ToolPermission::Restricted {
            allow: vec!["read".into(), "ls".into()],
            deny: vec![],
        },
        NetworkPermission::Enabled,
    );
    assert_eq!(
        decide(&named, json!([["ls", {}], ["grep", {"pattern":"x"}]])),
        json!([true, false])
    );
}

/// The bridge hands the refused names to the app-server when a session starts
/// and again when it resumes, so a cold resume cannot bring the tools back.
#[test]
fn the_zcode_bridge_sends_the_denylist_on_create_and_resume() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let p = plain(HarnessProvider::Zcode, "read_only");
    let denied = derive(HarnessProvider::Zcode, &p).zcode_permission()["disallowedTools"].clone();
    let backend = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../permissions/backends/zcode");
    let mounted = root.display().to_string();
    // The container paths, moved into this directory.
    let bridge = fs::read_to_string(backend.join("bridge.mjs"))
        .unwrap()
        .replace("/run/devdesk", &mounted);
    fs::write(root.join("bridge.mjs"), bridge).unwrap();
    fs::copy(
        backend.join("tool-policy.mjs"),
        root.join("tool-policy.mjs"),
    )
    .unwrap();
    fs::write(root.join("permission"), serde_json::to_string(&p).unwrap()).unwrap();
    fs::write(root.join("instructions"), "fixture").unwrap();
    fs::write(root.join("config.json"), json!({"credential":"FIXTURE_KEY","model":"m","toolDenylist":denied,
        "providers":{"config":{"providerConfigRules":{"providerRules":[{"config":{"access":{}}}]}}}}).to_string()).unwrap();
    let server = root.join("zcode");
    fs::write(
        &server,
        format!(
            "#!/usr/bin/env node\n{}",
            r#"
        const {appendFileSync}=require('node:fs');
        require('node:readline').createInterface({input:process.stdin}).on('line',line=>{
            const frame=JSON.parse(line);
            appendFileSync(process.env.FIXTURE_LOG,line+'\n');
            console.log(JSON.stringify({id:frame.id,result:{session:{sessionId:'session-1'}}}));
        });"#
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&server, fs::Permissions::from_mode(0o755)).unwrap();
    for (method, expected) in [
        ("session/new", "session/create"),
        ("session/load", "session/resume"),
    ] {
        let log = root.join(expected.replace('/', "-"));
        let request = root.join("request");
        fs::write(
            &request,
            format!(
                "{}\n",
                json!({"jsonrpc":"2.0","id":1,"method":method,
            "params":{"cwd":"/work","sessionId":"session-1","mcpServers":[]}})
            ),
        )
        .unwrap();
        let output = std::process::Command::new("sh")
            .args([
                "-c",
                "(cat request; sleep 2) | node bridge.mjs config.json instructions marker",
            ])
            .current_dir(root)
            .env(
                "PATH",
                format!("{mounted}:{}", std::env::var("PATH").unwrap()),
            )
            .env("FIXTURE_KEY", "fixture")
            .env("FIXTURE_LOG", &log)
            .output()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("session-1"),
            "{output:?}"
        );
        let sent = fs::read_to_string(&log).unwrap();
        let frame: Value = sent
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|frame| frame["method"] == expected)
            .unwrap();
        assert_eq!(frame["params"]["toolDenylist"], denied, "{expected}");
        assert!(denied.as_array().unwrap().contains(&json!("Write")));
    }
}

/// Claude Code's hook, run as the CLI runs it, answers as the derived tool list does.
#[test]
fn the_claude_hook_decides_what_the_derivation_shows() {
    let directory = tempfile::tempdir().unwrap();
    let policy = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../permissions/backends/acp/tool-policy.mjs");
    let frozen = directory.path().join("permission");
    // The mounted paths of a container, at places this test may write.
    let module = directory.path().join("tool-policy.mjs");
    fs::write(
        &module,
        fs::read_to_string(policy)
            .unwrap()
            .replace("/run/devdesk/permission", frozen.to_str().unwrap()),
    )
    .unwrap();
    let hook = std::str::from_utf8(permissions::CLAUDE_HOOK)
        .unwrap()
        .replace("/run/devdesk/tool-policy.mjs", module.to_str().unwrap());
    let marker = directory.path().join("policy-loaded");
    let run = |event: &Value| {
        use std::io::Write;
        let mut child = std::process::Command::new("node")
            .args(["--input-type=module", "-e", &hook])
            .arg(&marker)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(event.to_string().as_bytes()).unwrap();
        drop(input);
        let output = child.wait_with_output().unwrap();
        let answer: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
        (
            output.status.code().unwrap(),
            answer["hookSpecificOutput"]["permissionDecision"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
    };
    let call = |tool: &str, path: &str| {
        run(&json!({"hook_event_name":"PreToolUse","tool_name":tool,
            "tool_input":{"file_path":path,"command":"x"}}))
        .1
    };
    for mode in ["read_only", "scoped_write", "full"] {
        let mut p = plain(HarnessProvider::ClaudeCode, mode);
        fs::write(&frozen, serde_json::to_vec(&p).unwrap()).unwrap();
        let view = derive(HarnessProvider::ClaudeCode, &p);
        for (name, _) in native(HarnessProvider::ClaudeCode) {
            let expected = if view.allows(name) { "allow" } else { "deny" };
            assert_eq!(call(name, "/work/src/a"), expected, "{mode} {name}");
        }
        for (tool, path) in [
            ("Read", "/etc/passwd"),
            ("Read", "/credentials/claude/.credentials.json"),
            ("Read", "/state/claude/projects/-work/s.jsonl"),
            ("Agent", "/work/src/a"),
            ("WebFetch", "/work/src/a"),
        ] {
            assert_eq!(call(tool, path), "deny", "{mode} {tool} {path}");
        }
        assert_eq!(call("mcp__devdesk__lookup", "/work"), "allow");
        p.approval = ApprovalPolicy::OnRequest;
        fs::write(&frozen, serde_json::to_vec(&p).unwrap()).unwrap();
        let asked = if view.allows("Bash") { "ask" } else { "deny" };
        assert_eq!(call("Bash", "/work/src/a"), asked, "{mode}");
        assert_eq!(call("Read", "/work/src/a"), "allow");
    }
    assert!(!marker.exists());
    assert_eq!(run(&json!({"hook_event_name":"SessionStart"})).0, 0);
    assert_eq!(fs::read(&marker).unwrap(), b"devdesk.claude.policy.v1");
    // Without the frozen permission nothing runs: exit 2 blocks the call.
    fs::remove_file(&frozen).unwrap();
    assert_eq!(
        run(&json!({"hook_event_name":"PreToolUse","tool_name":"Read"})),
        (2, String::new())
    );
}

#[test]
fn the_frozen_shell_permission_answers_the_provider_when_nobody_is_asked() {
    let provider = HarnessProvider::Mcode;
    let freeze = |filesystem, writable: &[&str], tools| {
        permissions(
            provider,
            filesystem,
            writable,
            tools,
            NetworkPermission::Enabled,
        )
    };
    let ask = |kind: &str| {
        json!({"sessionId":"s","toolCall":{"kind":kind,"toolCallId":"perm_1"},"options":[
            {"kind":"allow_always","name":"Always allow","optionId":"allow-always"},
            {"kind":"allow_once","name":"Allow once","optionId":"allow-once"},
            {"kind":"reject_once","name":"Deny","optionId":"deny"}]})
    };
    let grant = |p: &ExecutionPermissions, request: &Value| {
        acp::frozen_grant(provider, p, request).map(str::to_owned)
    };
    let command = ask("execute");
    let full = freeze(FullAccess, &["."], ToolPermission::AllAvailable);
    assert_eq!(grant(&full, &command).as_deref(), Some("allow-once"));
    assert_eq!(grant(&full, &ask("edit")), None);
    let asked = ExecutionPermissions {
        approval: ApprovalPolicy::OnRequest,
        ..full
    };
    assert_eq!(grant(&asked, &command), None);

    let named = ToolPermission::Restricted {
        allow: vec!["read".into()],
        deny: vec![],
    };
    for limited in [
        freeze(FullAccess, &["."], named),
        freeze(ReadOnly, &[], ToolPermission::AllAvailable),
        freeze(scoped(), &["src"], ToolPermission::AllAvailable),
    ] {
        assert_eq!(grant(&limited, &command), None);
    }
}
