//! What a role of the deployment settles before it works: where Control listens, which container
//! engine a Runtime uses, and when the service manager may count the process as started.
use super::*;
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};

/// `listen`: one address of this machine. Names are refused, because they may change their meaning.
pub(super) fn listen(cfg: &Value) -> Outcome<IpAddr> {
    match cfg.get("listen") {
        None => Ok(Ipv4Addr::LOCALHOST.into()),
        Some(value) => value
            .as_str()
            .and_then(|text| text.parse::<IpAddr>().ok())
            .filter(|address| !address.is_multicast() && *address != Ipv4Addr::BROADCAST)
            .ok_or_else(|| {
                format!("invalid_listen {value}: expected an IP address of this machine")
            }),
    }
}

pub(super) async fn bind(cfg: &Value, port: u16) -> Outcome<tokio::net::TcpListener> {
    let address = SocketAddr::new(listen(cfg)?, port);
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .map_err(|error| format!("bind_failed {address}: {error}"))?;
    if !address.ip().is_loopback() {
        let said = "without TLS: only a trusted proxy may reach this port";
        let place = json!({"address":address.to_string(),"message":said});
        journal::write(Warn, "listener.unprotected", place);
    }
    Ok(listener)
}

/// `containers`: the rootless engine of this node and the directory for the files of handlers.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Containers {
    socket: PathBuf,
    directory: PathBuf,
}

/// Only a Runtime runs handlers and only an executor runs agents, so the other roles must not even
/// name an engine.
pub(super) fn containers(cfg: &Value, role: &str) -> Outcome<()> {
    let Some(value) = cfg.get("containers") else {
        return Ok(());
    };
    checked(
        matches!(role, "runtime" | "agent"),
        "containers_runtime_only",
    )?;
    let place: Containers = serde_json::from_value(value.clone())
        .map_err(|error| format!("invalid_containers: {error}"))?;
    devdesk_adapters::domain_packages::sandbox::deploy(&place.socket, &place.directory)
        .map_err(|error| format!("{} {}", error.code, error.message))
}

/// A credential that systemd handed to this service. It belongs to root and an access list names
/// the service. The mask of that list shows up as a right of the group, which is root's own.
#[cfg(unix)]
pub(super) fn credential(path: &Path, meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    let given = std::env::var_os("CREDENTIALS_DIRECTORY");
    granted(
        path,
        given.as_deref().map(Path::new),
        (meta.uid(), meta.gid(), meta.mode()),
    )
}

#[cfg(unix)]
fn granted(path: &Path, given: Option<&Path>, (user, group, mode): (u32, u32, u32)) -> bool {
    given.is_some_and(|given| given.is_absolute() && path.parent() == Some(given))
        && (user, group) == (0, 0)
        && mode & 0o037 == 0
}

/// Tells systemd that the role works (`READY=1`) or ends (`STOPPING=1`). Without a service
/// manager nobody listens.
pub(super) fn tell(state: &str) {
    #[cfg(unix)]
    if let Some(socket) = std::env::var_os("NOTIFY_SOCKET") {
        let sent = std::os::unix::net::UnixDatagram::unbound()
            .and_then(|out| out.send_to(state.as_bytes(), socket));
        if let Err(error) = sent {
            let why = json!({"message":error.to_string()});
            journal::write(Warn, "manager.unreached", why);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_listens_on_loopback_unless_an_address_is_named() {
        assert!(listen(&json!({})).unwrap().is_loopback());
        for address in ["10.0.0.5", "0.0.0.0", "::1", "fd00::5"] {
            assert_eq!(
                listen(&json!({"listen":address})).unwrap().to_string(),
                address
            );
        }
        for wrong in [
            json!("control.example"),
            json!("10.0.0.5:80"),
            json!("10.0.0"),
            json!("224.0.0.1"),
            json!("255.255.255.255"),
            json!(""),
            json!(null),
            json!(80),
        ] {
            let refusal = listen(&json!({"listen":wrong})).unwrap_err();
            assert!(refusal.starts_with("invalid_listen"), "{refusal}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn only_a_credential_of_the_service_manager_may_show_a_right_of_the_group() {
        let given = Some(Path::new("/run/credentials/devdesk@control.service"));
        let file = Path::new("/run/credentials/devdesk@control.service/cluster");
        assert!(granted(file, given, (0, 0, 0o100440)));
        assert!(!granted(file, given, (0, 0, 0o100444)));
        assert!(!granted(file, given, (0, 0, 0o100460)));
        assert!(!granted(file, given, (0, 990, 0o100440)));
        assert!(!granted(file, given, (990, 0, 0o100440)));
        assert!(!granted(file, None, (0, 0, 0o100440)));
        assert!(!granted(
            Path::new("/etc/devdesk/control.json"),
            given,
            (0, 0, 0o100440)
        ));
    }

    #[test]
    fn an_engine_is_named_completely_and_by_a_runtime_only() {
        let refusal = |value: Value, role| containers(&json!({"containers":value}), role);
        containers(&json!({}), "control").unwrap();
        let whole = json!({"socket":"/run/engine.sock","directory":"/nowhere/handlers"});
        for role in ["control", "adapter"] {
            assert_eq!(
                refusal(whole.clone(), role).unwrap_err(),
                "containers_runtime_only"
            );
        }
        for wrong in [
            json!({"socket":"/run/engine.sock"}),
            json!({"socket":"/run/engine.sock","directory":"/nowhere","image":"x"}),
            json!("/run/engine.sock"),
            json!(null),
        ] {
            let error = refusal(wrong, "runtime").unwrap_err();
            assert!(error.starts_with("invalid_containers"), "{error}");
        }
        let relative = json!({"socket":"engine.sock","directory":"/nowhere"});
        for wrong in [whole, relative] {
            let error = refusal(wrong, "runtime").unwrap_err();
            assert!(error.starts_with("invalid_handler_directory"), "{error}");
        }
    }
}
