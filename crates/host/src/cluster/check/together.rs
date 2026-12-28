//! Fields that are only wrong together, and texts that follow a syntax of their own. Where the
//! start has a function that reads a field, that function is asked: this file only says where the
//! mistake is and what was expected. Nothing is said twice about a field with a wrong shape.
use super::*;
use devdesk_adapters::{outbound_http, service_cluster::settings};

pub(super) struct Rules<'a> {
    pub cfg: &'a Value,
    pub found: &'a mut Vec<Finding>,
}
impl Rules<'_> {
    /// Whether the shape of these fields is right.
    pub fn sound(&self, fields: &[&str]) -> bool {
        !self.found.iter().any(|finding| {
            let field = finding.at.first().map_or("", String::as_str);
            !finding.works && finding.kind != Kind::OtherRole && fields.contains(&field)
        })
    }
    fn add(&mut self, at: &[&str], kind: Kind, expected: &str, found: &str) {
        let at = at.iter().map(|step| (*step).to_owned()).collect();
        self.found.push(Finding::new(at, kind, expected, found));
    }
    pub fn conflict(&mut self, at: &[&str], expected: &str, found: &str) {
        self.add(at, Kind::Conflict, expected, found);
    }
    pub fn invalid(&mut self, at: &[&str], expected: &str, found: &str) {
        self.add(at, Kind::Invalid, expected, found);
    }
    fn missing(&mut self, at: &[&str], expected: &str) {
        self.add(at, Kind::Missing, expected, "没有写");
    }
    /// It works, but hardly as somebody meant it.
    fn hint(&mut self, at: &[&str], expected: &str, found: &str) {
        self.conflict(at, expected, found);
        if let Some(last) = self.found.last_mut() {
            last.works = true;
        }
    }
    fn on(&self, field: &str) -> bool {
        self.cfg[field] == true
    }
    fn has(&self, field: &str) -> bool {
        self.cfg.get(field).is_some()
    }
}
fn entries(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}
fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

pub(super) fn rules(who: Who, named: bool, cfg: &Value, found: &mut Vec<Finding>) {
    let mut rules = Rules { cfg, found };
    if who == Who::Agent {
        return rules.executor();
    }
    rules.database();
    if who == Who::Migrate {
        return;
    }
    rules.durability();
    for place in ["", "mirror"] {
        rules.objects(place);
    }
    rules.listener();
    rules.role(who, named);
    rules.mode(who);
    rules.trust();
    rules.receivers();
    rules.peers();
    rules.targets(who);
    rules.agents();
    rules.recognition();
    if rules.sound(&["retention"]) && retention::Policy::of(cfg).is_err() {
        rules.invalid(&["retention"], "时长小于 2 的 62 次方毫秒", "超出范围");
    }
}

impl Rules<'_> {
    fn database(&mut self) {
        let Some(address) = self.cfg["database"].as_str() else {
            return;
        };
        match settings::exposed(address) {
            Err(_) => self.invalid(
                &["database"],
                "PostgreSQL 地址。sslmode 可取 verify-full、require 或 disable，\
                 sslrootcert 只与前两种一起使用，每个参数只写一次",
                "不能识别的地址",
            ),
            Ok(true) => {
                let at = ["database"];
                let expected = "写明 sslmode=verify-full，网络已有保护时写 sslmode=disable";
                let found = "连接其他机器，没有写明是否加密";
                if self.on("bootstrap") {
                    self.conflict(&at, expected, found);
                } else {
                    self.hint(&at, expected, found);
                }
            }
            Ok(false) => {}
        }
    }
    fn durability(&mut self) {
        let durability = &self.cfg["durability"];
        if durability.is_null() {
            let expected = "写出 durability，主库崩溃时才不会丢失已确认的请求";
            self.hint(&["durability"], expected, "没有写");
            return;
        }
        if !durability["manager"].is_null() {
            for field in ["timeline", "standby"] {
                if durability.get(field).is_some() {
                    let expected = "与 manager 二选一：有管理器时由它给出";
                    self.conflict(&["durability", field], expected, "两者都写了");
                }
            }
        }
        if self.sound(&["durability"]) && settings::durable(durability).is_err() {
            self.invalid(&["durability"], "见数据库高可用", "不能识别的设置");
        }
    }
    /// The object store itself, or its `mirror`.
    fn objects(&mut self, place: &str) {
        let part = if place.is_empty() {
            self.cfg
        } else {
            &self.cfg[place]
        };
        if !part.is_object() {
            return;
        }
        let at = |field: &'static str| {
            let steps = [place, field];
            steps.into_iter().filter(|step| !step.is_empty()).collect()
        };
        let options = &part["object_store"];
        let written = |of: &Value, field: &str| of.get(field).is_some();
        let sources = ["credentials_file", "credentials_command"];
        let sources = sources.map(|field| written(options, field));
        let fetched = sources.contains(&true);
        let before = self.found.len();
        for field in ["access", "secret"] {
            let given = written(part, field);
            let place: Vec<&str> = at(field);
            if fetched && given {
                let expected = "使用 credentials_file 或 credentials_command 时不写";
                self.conflict(&place, expected, "两种凭据都写了");
            } else if !fetched && !given {
                let expected = "access 与 secret 成对写出，或在 object_store 中写 \
                                credentials_file 或 credentials_command";
                self.missing(&place, expected);
            }
        }
        let mut inner: Vec<&str> = at("object_store");
        if sources == [true, true] {
            inner.push("credentials_command");
            self.conflict(&inner, "与 credentials_file 二选一", "两者都写了");
        } else if fetched && written(options, "session_token") {
            inner.push("session_token");
            let expected = "只与 access、secret 一起使用";
            self.conflict(&inner, expected, "凭据来自文件或程序");
        }
        let fields = ["bucket", "access", "secret", "object_store", "mirror"];
        if before == self.found.len() && self.sound(&fields) && Objects::open(part, "").is_err() {
            let place: Vec<&str> = at("access");
            let expected = "access、secret 与会话令牌为可见 ASCII 字符，不含引号和反斜线，\
                            access 与 secret 不含冒号";
            self.invalid(&place, expected, "凭据含有不能使用的字符");
        }
        let trimmed = |value: &Value| value.as_str().map(|s| s.trim_end_matches('/').to_owned());
        let main = trimmed(&self.cfg["bucket"]);
        if !place.is_empty() && main.is_some() && trimmed(&part["bucket"]) == main {
            self.conflict(&["mirror", "bucket"], "与主存储不同的桶", "与 bucket 相同");
        }
    }
    fn listener(&mut self) {
        let expected = "本机的 IP 地址，不接受主机名";
        if self.sound(&["listen"]) && startup::listen(self.cfg).is_err() {
            self.invalid(&["listen"], expected, "不是可以监听的 IP 地址");
        }
        let place = &self.cfg["metrics"];
        let own = json!({"listen":place["listen"]});
        if place["listen"].is_string() && startup::listen(&own).is_err() {
            self.invalid(&["metrics", "listen"], expected, "不是可以监听的 IP 地址");
        } else if self.sound(&["metrics"]) && scrape::Place::of(self.cfg).is_err() {
            let expected = "监听本机以外的地址时必须写，至少 32 个字符";
            self.missing(&["metrics", "token"], expected);
        }
    }

    /// What a role has to have, and what a file has to leave out that another one names.
    fn role(&mut self, who: Who, named: bool) {
        let alone: &[&str] = match who {
            _ if !named => &[],
            Who::Control => &["catalog", "metrics"],
            Who::Peer => &["metrics"],
            _ => &["runtime_pool", "containers", "metrics"],
        };
        for field in alone.iter().filter(|field| self.cfg.get(**field).is_some()) {
            let expected = "只写在主配置中";
            self.found.push(Finding::new(
                vec![(*field).to_owned()],
                Kind::OtherRole,
                expected,
                "写在成员配置中",
            ));
        }
        if who == Who::Control && !self.has("tokens") {
            self.missing(&["tokens"], "Control 至少有一个令牌");
        }
        if who == Who::Adapter {
            for (field, expected) in [
                ("adapter_identity", "适配器的主体，role 为 adapter"),
                ("adapter_keys", "每个目标的出站凭据"),
            ] {
                if !self.has(field) {
                    self.missing(&[field], expected);
                }
            }
        }
        if who == Who::Peer && self.has("dependencies") {
            let expected = "被委托的部署不能再委托";
            self.conflict(&["dependencies"], expected, "写了 dependencies");
        }
    }
    /// The ways a deployment can be run in, and what each of them excludes.
    fn mode(&mut self, who: Who) {
        if self.on("recovery_only") {
            for field in ["bootstrap", "catalog"] {
                if self.on(field) || self.cfg[field].is_object() {
                    self.conflict(&[field], "与 recovery_only 二选一", "两者都写了");
                }
            }
            if who == Who::Peer {
                self.conflict(&["recovery_only"], "被委托的部署须能执行请求", "true");
            }
        }
        if self.on("transaction_only") {
            for field in ["managed_release", "arbitration"] {
                if self.on(field) || self.cfg[field].is_object() {
                    self.conflict(&[field], "不与 transaction_only 一起使用", "两者都写了");
                }
            }
        }
        if self.on("managed_release") {
            if !self.has("protocol") {
                self.missing(&["protocol"], "受管发布的协议版本：1 或 2");
            }
            if list(&self.cfg["trusted_keys"]).next().is_none() {
                self.missing(
                    &["trusted_keys"],
                    "受管发布的包必须签名，至少写一把发布公钥",
                );
            }
        }
        if self.on("transaction_only") || self.on("recovery_only") {
            return;
        }
        for field in ["digest", "packages"] {
            if !self.has(field) {
                self.missing(&[field], "基准包的摘要，以及摘要到本机路径的映射");
            }
        }
        let named = self.cfg["digest"].as_str();
        if let Some(digest) = named.filter(|_| self.sound(&["digest", "packages"]))
            && self.cfg["packages"].get(digest).is_none()
        {
            self.conflict(&["digest"], "packages 中的一项", "packages 中没有这个摘要");
        }
    }

    fn trust(&mut self) {
        let keys = &self.cfg["trusted_keys"];
        if self.sound(&["trusted_keys"]) && keys.is_array() && release::keys(self.cfg).is_err() {
            let expected = "有效的 Ed25519 公钥，key_id 和公钥都不重复";
            self.invalid(&["trusted_keys"], expected, "公钥无效或重复");
        }
        let member = |field: &str, digest: &str| list(&self.cfg[field]).any(|v| v == digest);
        let mut wrong = vec![];
        let listed = self.has("authorized_digests");
        for (digest, _) in entries(&self.cfg["packages"]) {
            if member("revoked_digests", digest) {
                wrong.push((digest, "不在 revoked_digests 中的包", "已撤销"));
            } else if (listed || (self.on("strict_trust") && keys.is_null()))
                && !member("authorized_digests", digest)
            {
                wrong.push((digest, "列入 authorized_digests 的包", "没有授权"));
            }
        }
        for (digest, expected, found) in wrong {
            self.conflict(&["packages", digest], expected, found);
        }
        let until = self.cfg["capability_snapshot"]["expires_at"].as_u64();
        if until.is_some_and(|until| until <= admission::clock()) {
            let at = ["capability_snapshot", "expires_at"];
            self.invalid(&at, "将来的毫秒时间戳", "已经过期");
        }
        if self.cfg["capability_snapshot"]["revoked"] == true {
            let at = ["capability_snapshot", "revoked"];
            self.invalid(&at, "false，或换一份有效的快照", "整份快照已撤销");
        }
    }

    /// The addresses this deployment sends to.
    fn receivers(&mut self) {
        let url = &self.cfg["webhook"]["url"];
        let sent = |url: &str| outbound_http::parse_target(url, false).is_ok();
        if self.sound(&["webhook"]) && url.as_str().is_some_and(|url| !sent(url)) {
            let expected = "公网的 HTTPS 地址，使用域名，不带凭据";
            self.invalid(&["webhook", "url"], expected, "不能投递的地址");
        }
        let given = &self.cfg["alerts"];
        if !given.is_object() || !self.sound(&["alerts", "webhook"]) {
            return;
        }
        match (given.get("url"), given.get("secret")) {
            (Some(_), None) => return self.missing(&["alerts", "secret"], "与 url 成对写出"),
            (None, Some(_)) => return self.missing(&["alerts", "url"], "与 secret 成对写出"),
            (None, None) if self.cfg["webhook"].is_null() => {
                let expected = "接收地址。没有 webhook 时必须写出 url 和 secret";
                return self.missing(&["alerts", "url"], expected);
            }
            _ => {}
        }
        if given.get("ca").is_some() && given["private"] != true {
            let expected = "只用于内网接收方，同时写 private: true";
            return self.conflict(&["alerts", "ca"], expected, "private 不是 true");
        }
        let url = given["url"].as_str().or(url.as_str()).unwrap_or_default();
        let client = if given["private"] == true {
            outbound_http::Client::inside(None)
        } else {
            outbound_http::Client::strict()
        };
        if client.is_ok_and(|client| client.accepts(url).is_err()) {
            let expected = "公网的 HTTPS 地址。内网地址另写 private: true";
            self.invalid(&["alerts", "url"], expected, "不能投递的地址");
        }
    }

    fn peers(&mut self) {
        if !self.sound(&["dependencies", "delegate_files"]) {
            return;
        }
        let both = [
            ("dependencies", "delegate_files", "被委托部署的私有配置"),
            ("delegate_files", "dependencies", "对这个服务的授权"),
        ];
        for (from, to, what) in both {
            let missing: Vec<_> = entries(&self.cfg[from])
                .filter(|(service, _)| self.cfg[to].get(service.as_str()).is_none())
                .collect();
            for (service, _) in missing {
                self.missing(&[to, service], &format!("{what}，因为 {from} 中有它"));
            }
        }
    }

    fn targets(&mut self, who: Who) {
        let now = admission::clock();
        for (name, route) in entries(&self.cfg["saga_targets"]) {
            let keyless = !self.cfg["adapter_keys"][name.as_str()].is_string();
            if who == Who::Adapter && self.has("adapter_keys") && keyless {
                let expected = "saga_targets 中每个目标的出站凭据";
                self.missing(&["adapter_keys", name], expected);
            }
            if !self.sound(&["saga_targets"]) {
                continue;
            }
            if route["target"] != *name {
                let expected = "与它在 saga_targets 中的名称相同";
                self.conflict(&["saga_targets", name, "target"], expected, "名称不同");
            } else if let Err(code) = saga::usable(self.cfg, route, now) {
                let expected = "目标用当前公钥签名、尚未过期的证书，各字段与路由一致";
                self.invalid(&["saga_targets", name], expected, &code);
            }
        }
    }

    fn agents(&mut self) {
        let inventory = &self.cfg["agent_inventory"];
        for (role, binding) in entries(&self.cfg["agents"]) {
            for (name, tool) in entries(&binding["tools"]) {
                let usable = DomainPackages::usable_schema;
                if let Err(error) = kernel::tool::check(tool, inventory, usable) {
                    let expected = "可以执行的工具定义";
                    self.invalid(&["agents", role, "tools", name], expected, &error.message);
                }
            }
            let first = |field| kernel::policy::range(field).map_or(0, |(first, ..)| first);
            let stall = self.cfg["agent_stall_ms"].as_u64();
            let stall = stall.unwrap_or_else(|| first("agent_stall_ms"));
            if binding["grant_ms"].as_u64().unwrap_or(agent::GRANT_MS.0) > stall {
                let expected = "不大于 agent_stall_ms，否则正常执行的一轮会被报为停滞";
                self.hint(
                    &["agents", role, "grant_ms"],
                    expected,
                    "比 agent_stall_ms 长",
                );
            }
        }
        for field in ["agent_providers", "role_skills"] {
            for (key, entry) in entries(&self.cfg[field]) {
                let skill = field == "role_skills";
                let role = entry["role"].as_str().filter(|_| skill);
                let role = role.unwrap_or(if skill { "" } else { key });
                if !role.is_empty() && !self.cfg["agents"][role].is_object() {
                    self.conflict(
                        &[field, key],
                        "agents 中已有的岗位",
                        "agents 中没有这个岗位",
                    );
                } else if skill && self.sound(&["role_skills"]) {
                    let named = json!({"bindings":{"skill":key}});
                    if release::improvement::skill(self.cfg, &named).is_err() {
                        let expected = "名称为 [role, instructions] 的 SHA-256";
                        self.conflict(&[field, key], expected, "摘要与内容不符");
                    }
                }
            }
        }
    }

    fn recognition(&mut self) {
        let connections = &self.cfg["ocr_connections"];
        if self.sound(&["ocr_connections"]) {
            for (provider, connection) in entries(connections) {
                match crate::material_processor::ocr_policy::validate_endpoint(connection) {
                    Err(error) => {
                        let at = ["ocr_connections", provider, "endpoint"];
                        let expected =
                            "与 deployment 相符的地址：external 用 HTTPS，local 用本机地址";
                        self.conflict(&at, expected, &error.message);
                    }
                    Ok(true) => {
                        if connection["allow_external"] != true {
                            let at = ["ocr_connections", provider, "allow_external"];
                            self.conflict(&at, "外部服务须为 true", "没有允许发送到外部");
                        }
                        if connection.get("credential_env").is_none() {
                            let at = ["ocr_connections", provider, "credential_env"];
                            self.missing(&at, "外部服务须写明保存凭据的环境变量名");
                        }
                    }
                    Ok(false) => {}
                }
                if connection["allow_full_image"] != true && !connection["allowed_rects"].is_array()
                {
                    let at = ["ocr_connections", provider, "allowed_rects"];
                    self.missing(&at, "可以发送的区域，或写 allow_full_image: true");
                }
            }
        }
        if let Some(policy) = self.cfg.get("ocr").filter(|_| self.sound(&["ocr"]))
            && material::validate(policy).is_err()
        {
            let expected = "local_model 的 deployment 为 local";
            self.conflict(&["ocr", "candidates"], expected, "不支持的候选");
        }
    }

    fn executor(&mut self) {
        for (at, control) in list(&self.cfg["controls"]).enumerate() {
            let control = control.as_str().unwrap_or_default();
            if executor::config::address(control, "control").is_err() {
                let at = ["controls", &at.to_string()];
                let expected = "https:// 地址，本机可用 http://，不带凭据和参数";
                self.invalid(&at, expected, "不能使用的地址");
            }
        }
        self.listener();
        for (name, model) in entries(&self.cfg["models"]) {
            if let Some(endpoint) = model["endpoint"].as_str()
                && executor::config::address(endpoint, "endpoint").is_err()
            {
                let at = ["models", name, "endpoint"];
                let expected = "https:// 地址，本机可用 http://，不带凭据和参数";
                self.invalid(&at, expected, "不能使用的地址");
            }
            let size = |field: &str| model[field].as_u64();
            if size("max_output_tokens") > size("context_window")
                && size("context_window").is_some()
            {
                let at = ["models", name, "max_output_tokens"];
                self.conflict(&at, "不大于 context_window", "比 context_window 大");
            }
            if size("call_ms").is_some_and(|ms| ms > agent::GRANT_MS.2) {
                let at = ["models", name, "call_ms"];
                let expected = "不大于 120000，一轮授权最长这么久";
                self.hint(&at, expected, "比一轮授权长");
            }
        }
    }
}
