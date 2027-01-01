//! Adapter-level Dockerfile & container image recipe synthesis from pure domain specs.
use devdesk_domain::*;
use serde_json::json;

fn npm_package_name(package: &str) -> bool {
    fn component(value: &str) -> bool {
        value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    }
    package.len() <= 214
        && match package.strip_prefix('@') {
            Some(scoped) => scoped
                .split_once('/')
                .is_some_and(|(scope, name)| component(scope) && component(name)),
            None => component(package),
        }
}

const NPM_CLEANUP: &str = "npm cache clean --force \
&& rm -rf /root/.npm /root/.cache /root/.local/share/pnpm /tmp/npm-* /tmp/v8-compile-cache* \
&& find /usr/local/lib/node_modules -maxdepth 6 -type d \\( -name 'darwin-x64' -o -name 'darwin-arm64' -o -name 'win32-x64' -o -name 'win32-arm64' \\) -exec rm -rf {} + \
&& find /usr/local/lib/node_modules -type d \\( -path '*/better-sqlite3/deps' -o -path '*/build/Release/obj.target' \\) -exec rm -rf {} + \
&& find /usr/local/lib/node_modules -type f -name '*.map' -delete";

const INSTALL_ARCHIVE: &str = r#"
import { createHash } from 'node:crypto';
import { closeSync, createWriteStream, mkdtempSync, openSync, rmSync, statSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { Readable, Transform } from 'node:stream';
import { pipeline } from 'node:stream/promises';
const release = JSON.parse(process.argv[1])[process.env.TARGETARCH];
if (!release) throw new Error('Unsupported target architecture');
const scratch = mkdtempSync('/tmp/devdesk-release-');
try {
  const archive = `${scratch}/release.tar`;
  const response = await fetch(release.url, { signal: AbortSignal.timeout(300_000) });
  if (!response.ok || !response.body || !response.url.startsWith('https://')) {
    throw new Error('Runtime archive download failed');
  }
  const hash = createHash('sha256');
  let bytes = 0;
  const checksum = new Transform({ transform(chunk, _, done) {
    bytes += chunk.length;
    if (bytes > 512 * 1024 * 1024) return done(new Error('Runtime archive exceeds size limit'));
    hash.update(chunk);
    done(null, chunk);
  } });
  await pipeline(Readable.fromWeb(response.body), checksum, createWriteStream(archive, { mode: 0o600 }));
  if (hash.digest('hex') !== release.sha256.toLowerCase()) throw new Error('Runtime archive digest mismatch');
  const destination = `/usr/local/bin/${process.argv[2]}`;
  const output = openSync(destination, 'wx', 0o755);
  try {
    execFileSync('tar', ['-xOf', archive, '--', release.member], { stdio: ['ignore', output, 'inherit'] });
  } finally {
    closeSync(output);
  }
  if (statSync(destination).size === 0) throw new Error('Runtime archive member is empty');
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
"#;

/// Cargo reads this from the root of the container, above every source directory. The sandbox
/// has no network, so crates.io is the registry prepared for it
/// (`scripts/dev/prepare-cargo-cache.py`).
fn cargo_configuration() -> String {
    format!(
        "[source.crates-io]\nreplace-with = \"devdesk-prepared\"\n\n[source.devdesk-prepared]\nlocal-registry = \"{WORKSPACE_RUNTIME_DIRECTORY}/prepared/cargo\"\n"
    )
}

const INSTALL_RUST: &str = r#"
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
const [installers, toolchain, configuration] = process.argv.slice(1);
const installer = JSON.parse(installers)[process.env.TARGETARCH];
if (!installer) throw new Error('Unsupported target architecture');
const scratch = mkdtempSync('/tmp/devdesk-rust-');
try {
  const response = await fetch(installer.url, { signal: AbortSignal.timeout(300_000) });
  if (!response.ok || !response.url.startsWith('https://')) throw new Error('rustup download failed');
  const data = Buffer.from(await response.arrayBuffer());
  if (createHash('sha256').update(data).digest('hex') !== installer.sha256.toLowerCase()) {
    throw new Error('rustup digest mismatch');
  }
  writeFileSync(`${scratch}/rustup-init`, data, { mode: 0o755 });
  execFileSync(`${scratch}/rustup-init`, ['-y', '--no-modify-path', '--profile', 'minimal',
    '--default-toolchain', toolchain, '--component', 'clippy', '--component', 'rustfmt'],
    { stdio: 'inherit', env: { ...process.env, CARGO_HOME: '/opt/rust/cargo' } });
  for (const name of ['cargo', 'cargo-clippy', 'cargo-fmt', 'clippy-driver', 'rustc', 'rustdoc', 'rustfmt']) {
    symlinkSync(`/opt/rust/cargo/bin/${name}`, `/usr/local/bin/${name}`);
  }
  mkdirSync('/.cargo');
  writeFileSync('/.cargo/config.toml', configuration);
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
"#;

fn rust_instructions(rust: &RustToolchain) -> Result<String> {
    rust.validate()?;
    Ok(format!(
        "RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install --yes --no-install-recommends gcc g++ libc6-dev make pkg-config && rm -rf /var/lib/apt/lists/*\nARG TARGETARCH\nENV RUSTUP_HOME=\"/opt/rust/rustup\"\nRUN {}\n",
        json!([
            "node",
            "--input-type=module",
            "-e",
            INSTALL_RUST,
            json!(rust.installers).to_string(),
            rust.toolchain,
            cargo_configuration()
        ])
    ))
}

fn install_instructions(installation: &HarnessInstallation, version: &str) -> Result<String> {
    if let Some(source) = &installation.zcode_cli_source {
        let hex = |value: &str, len| {
            value.len() == len
                && value
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        };
        require(
            installation.package.is_none()
                && installation.npm_options.is_none()
                && installation.container_releases.is_empty()
                && hex(&source.commit, 40)
                && hex(&source.sha256, 64),
            "ZCode CLI 需要独占的固定源码提交及完整摘要",
        )?;
        return Ok(String::new());
    }
    if let Some(package) = &installation.package {
        require(
            !package.is_empty()
                && package
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"@/._-".contains(&c))
                && !package.starts_with('-')
                && installation.container_releases.is_empty(),
            "无效 Harness 安装包",
        )?;
        let Some(options) = &installation.npm_options else {
            return Ok(format!(
                "RUN npm install --global --omit=dev {package}@{version} && npm cache clean --force\n"
            ));
        };
        require(
            options.version.len() <= 160
                && options
                    .version
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_digit)
                && options
                    .version
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
                && npm_package_name(package)
                && options.allow_scripts.len() <= 32
                && options
                    .allow_scripts
                    .iter()
                    .all(|name| npm_package_name(name)),
            "npm 脚本策略需要有效安装版本和有限的包名白名单",
        )?;
        let mut args = vec![
            "npm".to_string(),
            "install".into(),
            "--global".into(),
            "--omit=dev".into(),
            "--strict-allow-scripts".into(),
        ];
        if options.include_optional {
            args.push("--include=optional".into());
        }
        if !options.allow_scripts.is_empty() {
            args.push(format!(
                "--allow-scripts={}",
                options.allow_scripts.join(",")
            ));
        }
        args.push(format!("{package}@{version}"));
        let mut exec = vec![
            "/bin/sh".to_string(),
            "-eu".into(),
            "-c".into(),
            format!(
                "npm install --global --ignore-scripts npm@{} && case \"$(npm config get strict-allow-scripts)\" in true|false) ;; *) echo 'npm strict script policy unavailable' >&2; exit 1 ;; esac && \"$@\" && {NPM_CLEANUP}",
                options.version
            ),
            "_".into(),
        ];
        exec.extend(args);
        return Ok(format!("RUN {}\n", json!(exec)));
    }

    require(
        installation.npm_options.is_none()
            && installation.container_releases.len() == 2
            && ["amd64", "arm64"]
                .iter()
                .all(|arch| installation.container_releases.contains_key(*arch)),
        "容器二进制安装需要 amd64 和 arm64 的固定发行资产",
    )?;
    let executable = &installation.entrypoint[0];
    installation
        .container_releases
        .values()
        .try_for_each(NativeRuntimeRelease::validate)?;
    require(
        npm_package_name(executable) && !executable.contains('/'),
        "容器二进制安装名称无效",
    )?;
    let archives = json!(installation.container_releases).to_string();
    Ok(format!(
        "ARG TARGETARCH\nRUN {}\n",
        json!([
            "node",
            "--input-type=module",
            "-e",
            INSTALL_ARCHIVE,
            archives,
            executable
        ])
    ))
}

pub fn compose_execution_recipe(
    harness: &ConfigurationRecord,
    sandbox: &ConfigurationRecord,
) -> Result<ExecutionRecipe> {
    let h: HarnessDefinition = harness.decode()?;
    let b: SandboxDefinition = sandbox.decode()?;
    let i = h
        .installation
        .ok_or_else(|| err("configuration_required", "Harness 缺少安装声明"))?;
    let build = b
        .build
        .ok_or_else(|| err("configuration_required", "Sandbox 缺少构建声明"))?;
    require(
        build
            .base_image
            .split_once("@sha256:")
            .is_some_and(|(_, d)| d.len() == 64 && d.bytes().all(|c| c.is_ascii_hexdigit())),
        "基础镜像需要不可变摘要",
    )?;
    require(
        build.packages.iter().all(|v| {
            !v.is_empty()
                && v.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"+._-".contains(&c))
        }),
        "无效系统包",
    )?;
    // Only an exact pin: no ranges, options or several packages in one entry.
    require(
        build.python_packages.iter().all(|v| {
            v.split_once("==").is_some_and(|(name, version)| {
                !name.is_empty()
                    && !version.is_empty()
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                    && version
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'.')
            })
        }),
        "Python 包必须写成固定版本 名称==版本",
    )?;
    require(!i.entrypoint.is_empty(), "Harness 缺少启动入口")?;
    let provider: HarnessProvider = serde_json::from_value(json!(h.provider))
        .map_err(|e| err("invalid_configuration", e.to_string()))?;
    let install = install_instructions(&i, &h.runtime_version)?;
    require(
        i.zcode_cli_source.is_none()
            || (provider == HarnessProvider::Zcode && i.entrypoint == ["zcode", "app-server"]),
        "固定 ZCode CLI 源码仅用于 ZCode app-server",
    )?;
    let mut identity = json!({"provider":h.provider,"version":h.runtime_version,"package":i.package,"files":i.files,"entrypoint":i.entrypoint,"environment":i.environment});
    if let Some(options) = &i.npm_options {
        identity["npm_options"] = json!(options);
    }
    if !i.container_releases.is_empty() {
        identity["container_releases"] = json!(i.container_releases);
    }
    if let Some(source) = &i.zcode_cli_source {
        identity["zcode_cli_source"] = json!(source);
    }
    let installation_identity = configuration_hash(&identity);
    if let Some(image) = build.prebuilt_images.get(&installation_identity) {
        let recipe = ExecutionRecipe {
            provider,
            version: h.runtime_version,
            license: i.license,
            files: vec![],
            image: Some(image.clone()),
            native_releases: i.native_releases,
        };
        recipe.validate()?;
        return Ok(recipe);
    }
    let canonical_dsh = provider == HarnessProvider::Dsh
        && !i
            .files
            .iter()
            .any(|file| file.path.starts_with("dsh-policy/"));
    let mut files = build.files;
    files.extend(i.files);
    if canonical_dsh {
        for (name, content) in [
            (
                "package.json",
                crate::permissions::DSH_POLICY_PACKAGE.as_bytes(),
            ),
            ("tool-policy.mjs", crate::permissions::DSH_TOOL_POLICY),
            ("bwrap-runner.sh", crate::permissions::DSH_RUNNER),
        ] {
            files.push(BuildInputFile {
                path: format!("dsh-policy/{name}"),
                content: std::str::from_utf8(content).map_err(crate::storage)?.into(),
            });
        }
    }
    const ZCODE_INSTALLER: &str = "zcode/build-cli.sh";
    if i.zcode_cli_source.is_some() {
        files.push(BuildInputFile {
            path: ZCODE_INSTALLER.into(),
            content: include_str!("../../../../scripts/release/build-zcode-cli.sh").into(),
        });
    }
    require(
        files.iter().all(|f| f.path != "Dockerfile"),
        "Dockerfile 由 Harness 与 Sandbox 组合生成",
    )?;
    let mut recipe = ExecutionRecipe {
        provider,
        version: h.runtime_version,
        license: i.license,
        files: vec![],
        image: None,
        native_releases: i.native_releases,
    };
    let mut system = build.packages.clone();
    if !build.python_packages.is_empty() && !system.iter().any(|p| p == "python3-pip") {
        system.push("python3-pip".into());
    }
    let mut dockerfile = format!(
        "FROM {}\nRUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install --yes --no-install-recommends {}{} && rm -rf /var/lib/apt/lists/*\n",
        build.base_image,
        system.join(" "),
        if i.zcode_cli_source.is_some() {
            " curl"
        } else {
            ""
        },
    );
    recipe.validate_version()?;
    if !build.python_packages.is_empty() {
        dockerfile.push_str(&format!(
            "RUN python3 -m pip install --no-cache-dir --break-system-packages {}\n",
            build.python_packages.join(" ")
        ));
    }
    dockerfile.push_str(&install);
    for file in &files {
        dockerfile.push_str(&format!(
            "COPY {} {}\n",
            serde_json::to_string(&file.path).unwrap(),
            serde_json::to_string(&format!("/opt/devdesk/{}", file.path)).unwrap()
        ));
    }
    if let Some(source) = i.zcode_cli_source {
        dockerfile.push_str(&format!(
            "RUN {}\nRUN ln -s /opt/devdesk/zcode-cli/zcode /usr/local/bin/zcode\n",
            json!([
                "/bin/sh",
                format!("/opt/devdesk/{ZCODE_INSTALLER}"),
                source.commit,
                source.sha256,
                "/opt/devdesk/zcode-cli"
            ])
        ));
    }
    for (key, value) in i.environment {
        require(
            key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
            "无效环境变量名",
        )?;
        dockerfile.push_str(&format!(
            "ENV {key}={}\n",
            serde_json::to_string(&value).unwrap()
        ));
    }
    // Last, so that the image shares every layer of the common sandbox.
    if let Some(rust) = &build.rust {
        dockerfile.push_str(&rust_instructions(rust)?);
    }
    dockerfile.push_str(&format!(
        "USER 1000:1000\nWORKDIR /work\nENTRYPOINT {}\n",
        serde_json::to_string(&i.entrypoint).unwrap()
    ));
    recipe.files.push(BuildInputFile {
        path: "Dockerfile".into(),
        content: dockerfile,
    });
    recipe.files.extend(files);
    recipe.validate()?;
    Ok(recipe)
}

pub fn harness_execution_recipe(
    state: &ProjectState,
    harness: &ConfigurationRecord,
) -> Result<ExecutionRecipe> {
    let selection = permission_selection(state)?;
    compose_execution_recipe(harness, state.configuration(&selection.sandbox_ref)?)
}
