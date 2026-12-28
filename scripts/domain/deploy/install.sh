#!/usr/bin/env bash
# Installs the accounts, directories and units of this release, and makes it /opt/devdesk.
# Run it as root from the release unpacked under /opt. It may run again at any time: it starts,
# stops and configures nothing else, and it leaves /etc/devdesk alone.
set -euo pipefail

here="$(cd -P -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
release="$(cd -P -- "$here/../../.." && pwd)"
# One engine runs the handlers of packages, the other one the agents.
engines=(devdesk-containers devdesk-agent-containers)

fail() {
  printf '%s\n' "$1" >&2
  exit 1
}
[[ $EUID == 0 ]] || fail '请用 root 执行'
[[ -d /run/systemd/system ]] || fail '本机不是由 systemd 启动的'
[[ -x "$release/devdesk-host" ]] || fail "$release 中没有 devdesk-host，请从完整的发布包运行"
for tool in podman newuidmap; do
  command -v "$tool" >/dev/null || fail "缺少 $tool，请先安装 podman 与 uidmap（或 shadow-utils）"
done
# The accounts of the services execute this release. Nobody but root may change it.
[[ "$(stat -c %u "$release")" == 0 && -z "$(find "$release" -perm /022 ! -type l -print -quit)" ]] ||
  fail "$release 必须属于 root，且其他用户不可写"

install -Dm644 "$here/devdesk.sysusers.conf" /etc/sysusers.d/devdesk.conf
install -Dm644 "$here/devdesk.tmpfiles.conf" /etc/tmpfiles.d/devdesk.conf
systemd-sysusers /etc/sysusers.d/devdesk.conf
systemd-tmpfiles --create /etc/tmpfiles.d/devdesk.conf

# Every id inside a container is one of these ids of the machine, and no real account.
for engine in "${engines[@]}"; do
  for kind in uid gid; do
    if ! grep -q "^$engine:" "/etc/sub$kind"; then
      first="$(awk -F: 'BEGIN { n = 524288 } $2 + $3 > n { n = $2 + $3 } END { print n }' "/etc/sub$kind")"
      usermod "--add-sub${kind}s" "$first-$((first + 65535))" "$engine"
    fi
  done
done

for unit in devdesk@.service devdesk-migrate.service; do
  install -Dm644 "$here/$unit" "/etc/systemd/system/$unit"
done
for role in control runtime adapter agent; do
  install -Dm644 "$here/devdesk@$role.service.d/role.conf" "/etc/systemd/system/devdesk@$role.service.d/role.conf"
done
for engine in "${engines[@]}"; do
  for unit in "$engine.socket" "$engine.service"; do
    install -Dm644 "$here/$unit" "/etc/systemd/user/$unit"
  done
done
ln -sfn "$release" /opt/devdesk
systemctl daemon-reload

# The user manager of an engine starts at boot, without anybody logging in.
for engine in "${engines[@]}"; do
  loginctl enable-linger "$engine"
  manager=(systemctl --user --machine="$engine@.host")
  for _ in $(seq 50); do
    "${manager[@]}" daemon-reload 2>/dev/null && break
    sleep 0.2
  done
  "${manager[@]}" enable --now --quiet "$engine.socket"
done

printf '已安装 %s\n下一步：写 /etc/devdesk/*.json，拉取处理器镜像，再运行 %s\n' \
  "$("$release/devdesk-host" --version)" /opt/devdesk/scripts/domain/deploy/check-node.py
