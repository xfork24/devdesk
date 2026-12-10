use super::*;

#[test]
fn pure_l0_host_runs_non_engineering_domain_and_gates_engineering_packages() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::open_with_adapters(
        root.path(),
        devdesk_adapters::noop_execution_adapters(root.path()).unwrap(),
    )
    .unwrap();
    let packages = workspace.domain_packages().unwrap();
    packages
        .activate_for_test(include_bytes!(
            "../../../../tests/fixtures/domain-packages/ecommerce-outbound-current.zip"
        ))
        .unwrap();
    let caps = devdesk_core::domain_protocol::Capabilities::current();
    #[cfg(not(feature = "builtin-engineering"))]
    {
        assert!(
            caps.extensions
                .iter()
                .all(|ext| !ext.id.starts_with("engineering.")),
            "pure L0 host must register zero engineering extensions: {:?}",
            caps.extensions
        );
        assert!(
            caps.extensions
                .iter()
                .any(|ext| ext.id == "core.workspace" && ext.version == 1),
            "pure L0 host ships built-in core.workspace/1"
        );
        assert!(
            caps.rpc.iter().all(|m| {
                !m.starts_with("git.")
                    && !m.starts_with("github.")
                    && !m.starts_with("repository.")
                    && !m.starts_with("tests.")
                    && !m.starts_with("workspace.")
                    && !m.starts_with("query.core.git.")
                    && m != "query.project_test_configuration"
                    && m != "query.repository"
                    && m != "workflow.delivery.republish"
            }),
            "pure L0 host capabilities must not expose engineering RPCs"
        );
        let err = packages
            .activate_for_test(include_bytes!(
                "../../../../tests/fixtures/domain-packages/software-development-current.zip"
            ))
            .unwrap_err();
        assert_eq!(err.code, "handler_unsupported");
    }
    #[cfg(feature = "builtin-engineering")]
    {
        assert!(
            caps.extensions
                .iter()
                .any(|ext| ext.reference() == "engineering.git/1")
        );
        assert!(caps.rpc.iter().any(|m| m == "repository.connect"));
        assert!(caps.rpc.iter().any(|m| m == "github.auth_status"));
    }
}
