//! Managed workers use an isolated Docker network. A small relay serves exactly
//! the approved host/port pairs and has no worker mounts or credentials.
use super::*;
use crate::process::{Output, capture_split};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::{IpAddr, SocketAddr},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use uuid::Uuid;

const RELAY_IMAGE: &str =
    "node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f";
const RELAY: &str = include_str!("../../runtime/egress-relay.cjs");
const OWNERSHIP: &str = "devdesk.egress";
static CONTROL_PLANE: OnceLock<(SocketAddr, url::Url)> = OnceLock::new();

pub fn register_control_plane(local: SocketAddr, origin: url::Url) -> Result<()> {
    CONTROL_PLANE
        .set((local, origin))
        .map_err(|_| err("invalid_configuration", "Host 控制面地址已登记"))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Route {
    pub(crate) host: String,
    upstream: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    dial_host: Option<IpAddr>,
    port: u16,
    private: bool,
    plaintext: bool,
}

fn parse(endpoint: &str) -> Result<url::Url> {
    let address = url::Url::parse(endpoint).map_err(storage)?;
    require(
        matches!(address.scheme(), "http" | "https")
            && address.host().is_some()
            && address
                .port_or_known_default()
                .is_some_and(|port| port != 0)
            && address.username().is_empty()
            && address.password().is_none()
            && address.fragment().is_none()
            && address.query().is_none(),
        "受控出站需要无凭据的 HTTP(S) 端点",
    )?;
    Ok(address)
}

impl Route {
    pub(crate) fn trusted(endpoint: &str, private: bool) -> Result<Self> {
        let address = parse(endpoint)?;
        let upstream = address.host_str().expect("validated host").to_owned();
        let port = address.port_or_known_default().expect("validated port");
        require(
            private || address.scheme() == "https",
            "公开出站端点必须使用 HTTPS",
        )?;
        require(
            !upstream.ends_with('.') && !upstream.eq_ignore_ascii_case("localhost"),
            "受控出站端点需要规范主机名",
        )?;
        require(
            CONTROL_PLANE.get().is_none_or(|(local, public)| {
                !(public.host_str() == Some(upstream.as_str())
                    && public.port_or_known_default() == Some(port)
                    || private && local.port() == port)
            }),
            "运行时出站不能授权 Host 操作者控制面",
        )?;
        let host = if let Some(url::Host::Ipv4(ip)) = address.host() {
            require(
                private && address.scheme() == "http",
                "IP 直连仅支持受信的私有 HTTP 模型",
            )?;
            format!(
                "model-{}.devdesk.internal",
                ip.to_string().replace('.', "-")
            )
        } else {
            require(
                !matches!(address.host(), Some(url::Host::Ipv6(_))),
                "当前 Docker 执行环境不支持 IPv6 直连",
            )?;
            upstream.clone()
        };
        Ok(Self {
            host,
            upstream,
            dial_host: None,
            port,
            private,
            plaintext: address.scheme() == "http",
        })
    }
}

pub(crate) fn installation_route(endpoint: &str) -> Result<Route> {
    let url = parse(endpoint)?;
    require(url.path() == "/", "安装出站授权使用精确 HTTPS 源")?;
    Route::trusted(endpoint, false)
}

pub(crate) fn runtime_routes(
    provider: HarnessProvider,
    model: Option<&ModelConnection>,
    mcp: Option<(&str, IpAddr)>,
    network: &NetworkPermission,
) -> Result<Vec<Route>> {
    let mut routes = Vec::new();
    if let Some(model) = model {
        routes.push(Route::trusted(
            &model.worker_endpoint,
            model.kind == ProviderKind::LocalServer,
        )?);
    } else if provider == HarnessProvider::Codex {
        for endpoint in [
            "https://api.openai.com",
            "https://chatgpt.com",
            "https://auth.openai.com",
        ] {
            routes.push(Route::trusted(endpoint, false)?);
        }
    }
    if provider == HarnessProvider::ClaudeCode {
        for endpoint in ["https://api.anthropic.com", "https://platform.claude.com"] {
            routes.push(Route::trusted(endpoint, false)?);
        }
    }
    if let Some((mcp, address)) = mcp {
        let mut route = Route::trusted(mcp, true)?;
        // On Linux, use the exact interface where the MCP server is bound.
        // Docker Desktop may map host-gateway to a different machine.
        route.dial_host = (!address.is_loopback()).then_some(address);
        routes.push(route);
    }
    match network {
        NetworkPermission::Disabled => {
            return Err(err(
                "permission_conflict",
                "Sandbox 网络关闭会阻止模型及工具桥连接",
            ));
        }
        NetworkPermission::Enabled => (),
        NetworkPermission::Allowlist { destinations } => {
            for destination in destinations {
                let route = installation_route(destination)?;
                if !routes.contains(&route) {
                    routes.push(route);
                }
            }
        }
    }
    require(!routes.is_empty(), "缺少可执行的出站白名单")?;
    Ok(routes)
}

pub(crate) fn model_worker_endpoint(model: &ModelConnection) -> Result<String> {
    let route = Route::trusted(
        &model.worker_endpoint,
        model.kind == ProviderKind::LocalServer,
    )?;
    if route.host == route.upstream {
        return Ok(model.worker_endpoint.clone());
    }
    let mut url = parse(&model.worker_endpoint)?;
    url.set_host(Some(&route.host)).map_err(storage)?;
    Ok(url.into())
}

fn cli(args: &[String]) -> Result<Output> {
    // Cold starts and the first exec contend for the daemon when several
    // isolated workers boot together. Keep lookup and teardown deadlines short.
    let seconds = match args.first().map(String::as_str) {
        Some("exec" | "start" | "create") => 60,
        Some("network")
            if args
                .get(1)
                .is_some_and(|op| matches!(op.as_str(), "create" | "connect")) =>
        {
            60
        }
        _ => 15,
    };
    capture_split("docker", args, Duration::from_secs(seconds))
}

fn required(args: Vec<String>, explanation: &str) -> Result<String> {
    let output = cli(&args)?;
    if output.code != 0 {
        return Err(err("runtime_egress_unavailable", explanation).technical_not_applied());
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim().to_owned())
        .map_err(storage)
}

fn inventory(kind: &str, operation: Uuid) -> Result<Vec<String>> {
    let args = if kind == "network" {
        vec!["network".into(), "ls".into()]
    } else {
        vec!["ps".into(), "-a".into()]
    };
    let ids = required(
        [
            args,
            vec![
                "--quiet".into(),
                "--filter".into(),
                format!("label={OWNERSHIP}={operation}"),
            ],
        ]
        .concat(),
        "无法核对操作所属的出站资源",
    )?;
    Ok(ids.lines().map(str::to_owned).collect())
}

pub(crate) fn cleanup(operation: Uuid, remove_network: bool) -> Result<()> {
    for container in inventory("container", operation)? {
        required(
            vec!["rm".into(), "-f".into(), container],
            "无法清理操作所属的出站代理",
        )?;
    }
    if remove_network {
        for network in inventory("network", operation)? {
            required(
                vec!["network".into(), "rm".into(), network],
                "无法清理操作所属的隔离网络",
            )?;
        }
    }
    Ok(())
}

/// Far longer than a Host takes from the network of an operation to its container.
const UNCLAIMED: Duration = Duration::from_secs(30 * 60);

/// Removes the networks and relays of operations that never got a container or lost it: their Host
/// was killed in between, or the engine refused the removal. A Host that lives keeps both until its
/// container exists, so only what stays without one for a long time is taken.
pub(crate) fn sweep() {
    static SEEN: Mutex<BTreeMap<Uuid, Instant>> = Mutex::new(BTreeMap::new());
    let labels = |command: &[&str], label: &str| -> Result<BTreeSet<Uuid>> {
        let mut args: Vec<String> = command.iter().map(|arg| (*arg).into()).collect();
        args.extend([
            format!("--filter=label={label}"),
            format!("--format={{{{.Label {label:?}}}}}"),
        ]);
        let listed = required(args, "无法核对出站资源的归属")?;
        Ok(listed.lines().filter_map(|id| id.parse().ok()).collect())
    };
    let found = labels(&["network", "ls"], OWNERSHIP).and_then(|mut owned| {
        owned.extend(labels(&["ps", "--all"], OWNERSHIP)?);
        Ok((owned, labels(&["ps", "--all"], "devdesk.operation")?))
    });
    let Ok((owned, used)) = found else {
        return;
    };
    let mut seen = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    for operation in unclaimed(&mut seen, &owned, &used, Instant::now()) {
        match cleanup(operation, true) {
            Ok(()) => eprintln!("egress of an ended operation removed: {operation}"),
            Err(error) => eprintln!("egress of an ended operation: {}", error.message),
        }
    }
}

/// Which operations have been without a container for the whole time. `seen` is kept between calls.
fn unclaimed(
    seen: &mut BTreeMap<Uuid, Instant>,
    owned: &BTreeSet<Uuid>,
    used: &BTreeSet<Uuid>,
    now: Instant,
) -> Vec<Uuid> {
    let idle: BTreeSet<_> = owned.difference(used).copied().collect();
    seen.retain(|operation, _| idle.contains(operation));
    idle.into_iter()
        .filter(|operation| {
            let since = *seen.entry(*operation).or_insert(now);
            now.saturating_duration_since(since) >= UNCLAIMED
        })
        .collect()
}

fn prepare_relay_image() -> Result<()> {
    let inspect = cli(&["image".into(), "inspect".into(), RELAY_IMAGE.into()])?;
    if inspect.code == 0 {
        return Ok(());
    }
    // This is a Host preparation action against a pinned source. Workers and
    // relay containers continue to launch with --pull=never.
    let pull = capture_split(
        "docker",
        &["pull".into(), RELAY_IMAGE.into()],
        Duration::from_secs(300),
    )?;
    if pull.code != 0 {
        return Err(
            err("runtime_egress_unavailable", "未能准备固定出站代理镜像").technical_not_applied(),
        );
    }
    Ok(())
}

pub(crate) struct Network {
    pub(crate) name: String,
    pub(crate) hosts: Vec<String>,
    operation: Uuid,
    committed: bool,
}
impl Network {
    pub(crate) fn set_up(operation: Uuid, routes: &[Route]) -> Result<Self> {
        crate::docker::require_local_daemon()?;
        require(!routes.is_empty(), "运行时出站目标数无效")?;
        prepare_relay_image()?;
        cleanup(operation, true)?;
        let mut network = Self {
            name: format!("devdesk-egress-{}", operation.simple()),
            hosts: Vec::new(),
            operation,
            committed: false,
        };
        let owned = format!("{OWNERSHIP}={operation}");
        required(
            vec![
                "network".into(),
                "create".into(),
                "--driver=bridge".into(),
                "--internal".into(),
                "--ipv6=false".into(),
                "--opt".into(),
                "com.docker.network.bridge.gateway_mode_ipv4=isolated".into(),
                "--label".into(),
                owned.clone(),
                "--label=devdesk.managed-by=devdesk".into(),
                "--label=devdesk.purpose=egress".into(),
                format!("--label=devdesk.run={operation}"),
                network.name.clone(),
            ],
            "Docker 未能建立无网关的运行时隔离网络",
        )?;
        let mut groups: BTreeMap<&str, BTreeMap<u16, &Route>> = BTreeMap::new();
        for route in routes {
            let previous = groups
                .entry(&route.host)
                .or_default()
                .insert(route.port, route);
            require(
                previous.is_none_or(|value| value == route),
                "出站端点的主机与端口映射冲突",
            )?;
        }
        for (index, (host, ports)) in groups.into_iter().enumerate() {
            let name = format!("{}-{}", network.name, index);
            let mut args = vec![
                "create".into(),
                "--name".into(),
                name.clone(),
                "--label".into(),
                owned.clone(),
                "--label=devdesk.managed-by=devdesk".into(),
                "--label=devdesk.purpose=egress".into(),
                format!("--label=devdesk.run={operation}"),
                "--network".into(),
                network.name.clone(),
                "--cap-drop=ALL".into(),
                "--security-opt=no-new-privileges".into(),
                "--read-only".into(),
                "--pids-limit=32".into(),
                "--memory=96m".into(),
                "--user=1000:1000".into(),
                "--pull=never".into(),
                "--log-driver=none".into(),
                "--sysctl=net.ipv4.ip_unprivileged_port_start=0".into(),
                "--tmpfs=/tmp:rw,noexec,nosuid,nodev,size=1m,mode=1777".into(),
            ];
            #[cfg(target_os = "linux")]
            if ports
                .values()
                .any(|route| route.upstream == "host.docker.internal")
            {
                args.push("--add-host=host.docker.internal:host-gateway".into());
            }
            args.extend([RELAY_IMAGE.into(), "node".into(), "-e".into(), RELAY.into()]);
            required(args, "无法创建受控出站代理，核对固定 Node 基础镜像")?;
            required(
                vec![
                    "network".into(),
                    "connect".into(),
                    "--gw-priority".into(),
                    "1".into(),
                    "bridge".into(),
                    name.clone(),
                ],
                "无法连接出站代理的上游网络",
            )?;
            // Resolve the isolated interface after start, then arm the bound listeners.
            required(vec!["start".into(), name.clone()], "无法启动受控出站代理")?;
            let inspect = format!(
                "{{{{(index .NetworkSettings.Networks {:?}).IPAddress}}}}",
                network.name
            );
            let address = required(
                vec!["inspect".into(), "--format".into(), inspect, name.clone()],
                "无法核对出站代理的隔离接口",
            )?;
            require(
                address.parse::<std::net::Ipv4Addr>().is_ok(),
                "出站代理缺少隔离接口",
            )?;
            // Only arm the proxy once. Read its readiness marker from the same
            // exec so the worker need not wait for a second cold Node process.
            let ready = required(
                vec![
                    "exec".into(),
                    name.clone(),
                    "node".into(),
                    "-e".into(),
                    "const f=require('node:fs');f.writeFileSync('/tmp/routes.pending',process.argv[1],{flag:'wx'});f.linkSync('/tmp/routes.pending','/tmp/routes');let n=1000;const t=setInterval(()=>{if(f.existsSync('/tmp/ready')){clearInterval(t);console.log('ready')}else if(--n===0)process.exit(1)},20)"
                        .into(),
                    serde_json::to_string(&(address.as_str(), ports.values().collect::<Vec<_>>()))
                        .map_err(storage)?,
                ],
                "无法启用受控出站规则",
            )?;
            require(ready == "ready", "出站代理没有返回启动回执")?;
            network.hosts.push(format!("{host}:{address}"));
        }
        Ok(network)
    }

    pub(crate) fn commit(mut self) {
        self.committed = true;
    }
}
impl Drop for Network {
    fn drop(&mut self) {
        if !self.committed {
            let _ = cleanup(self.operation, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_profiles_route_model_ip_without_changing_frozen_connection() {
        let endpoint = "http://172.17.0.1:11434/v1";
        let model = "fixture-model";
        let connection: ModelConnection = serde_json::from_value(json!({
            "provider":"ollama","kind":"local_server","route":"ollama",
            "protocol":"openai-completions","endpoint":endpoint,"worker_endpoint":endpoint,
            "host_gateway":false,"api_key_env":"","context_window":32768,"max_output_tokens":4096,
        }))
        .unwrap();
        let routed = model_worker_endpoint(&connection).unwrap();
        assert_eq!(routed, "http://model-172-17-0-1.devdesk.internal:11434/v1");

        let pi = crate::model_providers::pi_model_patch_at(&connection, model, &routed).unwrap();
        let dsh = crate::model_providers::dsh_model_patch_at(&connection, model, &routed).unwrap();
        assert!(pi.contains(&routed));
        assert!(dsh.contains(&routed));
        assert_eq!(connection.worker_endpoint, endpoint);
        assert_eq!(connection.output_budget(&BTreeMap::new()).unwrap(), 4096);
    }

    #[test]
    fn runtime_boundaries_only_admit_exact_destinations() {
        assert!(Route::trusted("https://user:secret@public.example", false).is_err());
        assert!(Route::trusted("http://public.example", false).is_err());
        assert!(Route::trusted("https://127.0.0.1", true).is_err());
        assert!(Route::trusted("http://127.0.0.1:11434", true).is_ok());
        assert!(
            runtime_routes(
                HarnessProvider::Codex,
                None,
                None,
                &NetworkPermission::Disabled
            )
            .is_err()
        );
        let explicit = NetworkPermission::Allowlist {
            destinations: vec!["https://packages.example".into()],
        };
        let routes = runtime_routes(
            HarnessProvider::Codex,
            None,
            Some((
                "http://host.docker.internal:39999/mcp",
                [172, 17, 0, 1].into(),
            )),
            &explicit,
        )
        .unwrap();
        assert_eq!(routes.len(), 5);
        assert!(
            routes
                .iter()
                .any(|route| route.host == "packages.example" && route.port == 443)
        );
    }

    #[test]
    fn control_plane_listener_and_public_origin_cannot_be_registered_as_egress() {
        register_control_plane(
            ([127, 0, 0, 1], 45931).into(),
            "https://control-plane.example:8443".parse().unwrap(),
        )
        .unwrap();
        assert!(Route::trusted("http://127.0.0.1:45931", true).is_err());
        assert!(Route::trusted("http://host.docker.internal:45931", true).is_err());
        assert!(Route::trusted("https://control-plane.example:8443", false).is_err());
        assert!(Route::trusted("http://127.0.0.1:45932", true).is_ok());
    }

    #[test]
    fn a_network_goes_only_after_it_stayed_without_a_container() {
        let [waiting, working] = [Uuid::new_v4(), Uuid::new_v4()];
        let owned = BTreeSet::from([waiting, working]);
        let used = BTreeSet::from([working]);
        let mut seen = BTreeMap::new();
        let start = Instant::now();
        let mut at = |minutes: u64, used: &BTreeSet<Uuid>| {
            let now = start + Duration::from_secs(minutes * 60);
            unclaimed(&mut seen, &owned, used, now)
        };
        assert!(at(0, &used).is_empty());
        assert!(at(29, &used).is_empty());
        // Its container came after all, and the time starts again when that is gone.
        assert!(at(30, &owned).is_empty());
        assert!(at(31, &used).is_empty());
        assert!(at(60, &used).is_empty());
        assert_eq!(at(61, &used), [waiting]);
    }

    #[test]
    #[ignore = "requires Docker supporting isolated bridge networks and the pinned base image"]
    fn docker_egress_allows_registered_fixture_and_denies_other_destinations() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let interface = crate::harness::bridge::listen_address().unwrap();
        let service = TcpListener::bind((interface, 0)).unwrap();
        let approved = service.local_addr().unwrap().port();
        let another = TcpListener::bind((interface, 0)).unwrap();
        let denied = another.local_addr().unwrap().port();
        let service = std::thread::spawn(move || {
            let (mut client, _) = service.accept().unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            assert!(client.read(&mut [0; 4096]).unwrap() > 0);
            client
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nfixture",
                )
                .unwrap();
        });
        let origin = format!("http://host.docker.internal:{approved}");
        let route = Route::trusted(&origin, true).unwrap();
        let operation = Uuid::new_v4();
        let network = Network::set_up(operation, &[route]).unwrap();
        let script = format!(
            "const a=await fetch('{origin}',{{signal:AbortSignal.timeout(4000)}}); if(await a.text()!=='fixture')process.exit(1); for(const target of ['http://host.docker.internal:{denied}', 'https://example.com']){{try{{await fetch(target,{{signal:AbortSignal.timeout(700)}});process.exit(2)}}catch{{}}}} console.log('fixture passed');",
        );
        let output = required(
            vec![
                "run".into(),
                "--rm".into(),
                "--pull=never".into(),
                "--network".into(),
                network.name.clone(),
                "--dns=127.0.0.1".into(),
                "--add-host".into(),
                network.hosts[0].clone(),
                RELAY_IMAGE.into(),
                "node".into(),
                "--input-type=module".into(),
                "-e".into(),
                script,
            ],
            "isolated worker probe failed",
        )
        .unwrap();
        assert_eq!(output, "fixture passed");
        service.join().unwrap();
        drop(network);
        assert!(inventory("container", operation).unwrap().is_empty());
        assert!(inventory("network", operation).unwrap().is_empty());
    }
}
