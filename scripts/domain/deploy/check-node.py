#!/usr/bin/env python3
"""What this machine still lacks to run the roles of the production cluster. Changes nothing.

  sudo /opt/devdesk/scripts/domain/deploy/check-node.py [--role control] [--role runtime] ...

Without --role it checks every role that has a file in /etc/devdesk, or all of them if there is none.
Every line is one requirement. The exit code is 1 while something is missing.
"""
import argparse
import grp
import ipaddress
import json
import os
from pathlib import Path
import platform
import pwd
import re
import socket
import stat
import subprocess
import sys
from urllib.parse import parse_qs, urlsplit

ROLES = ('control', 'runtime', 'adapter', 'agent')
# By the role that uses it: the account of the engine, the directory of `containers`, and who else
# may pass through that directory. Agents get no files from their node.
ENGINES = {
    'runtime': ('devdesk-containers', '/var/lib/devdesk-handlers', 'devdesk-containers', 0o2710),
    'agent': ('devdesk-agent-containers', '/var/lib/devdesk-agent/turns', 'devdesk-agent', 0o700),
}
HOST = Path('/opt/devdesk/devdesk-host')
CONTROLLERS = {'cpu', 'memory', 'pids'}
missing = []


def say(ok, name, found, fix=''):
    print(f"{'  OK  ' if ok else ' 缺少 '}{name}：{found}" + ('' if ok or not fix else f'\n        处理：{fix}'))
    if not ok:
        missing.append(name)
    return ok


def run(*command, account=None, limit=20):
    """Exit code and output of a command that only reads."""
    if account:
        # Even a remote Podman client reads local user configuration. Strip
        # the login session after PAM and use only the service's own home.
        try:
            home = pwd.getpwnam(account).pw_dir
        except KeyError:
            return 127, f'账户不存在：{account}'
        command = ('runuser', '-u', account, '--', '/usr/bin/env', '-i',
                   'PATH=/usr/bin:/bin', f'HOME={home}', f'USER={account}',
                   f'LOGNAME={account}', 'LANG=C.UTF-8', *command)
    try:
        done = subprocess.run(command, capture_output=True, text=True, timeout=limit, cwd='/')
    except (OSError, subprocess.TimeoutExpired) as error:
        return 127, str(error)
    return done.returncode, (done.stdout if done.returncode == 0 else done.stderr).strip()


def read(path):
    try:
        return Path(path).read_text().strip()
    except OSError:
        return None


def version(text):
    found = re.search(r'(\d+)\.?(\d*)', text or '')
    return (int(found[1]), int(found[2] or 0)) if found else (0, 0)


def account(name):
    try:
        return pwd.getpwnam(name)
    except KeyError:
        return None


def unit(name, *keys):
    _, out = run('systemctl', 'show', name, *(f'--property={key}' for key in keys))
    return dict(line.split('=', 1) for line in out.splitlines() if '=' in line)


def machine():
    say(version(platform.release()) >= (5, 13), '内核', platform.release(), '需要 5.13 或更高版本')
    _, out = run('systemctl', '--version')
    say(version(out) >= (250, 0), 'systemd', out.split('\n')[0], '需要 250 或更高版本')
    controllers = read('/sys/fs/cgroup/cgroup.controllers')
    say(controllers is not None and CONTROLLERS <= set(controllers.split()), 'cgroup v2',
        controllers or '未启用', '内核参数加 systemd.unified_cgroup_hierarchy=1 后重启')
    code, out = run('curl', '--version')
    say(code == 0 and version(out) >= (7, 75), 'curl', out.split('\n')[0][:40], '需要 7.75 或更高版本')
    code, out = run(str(HOST), '--version')
    say(code == 0, '程序', out, f'解包发布包后运行 install.sh，并确认是 {platform.machine()} 版本')


def member_of_docker(name):
    groups = os.getgrouplist(name, account(name).pw_gid)
    return any(grp.getgrgid(g).gr_name in ('docker', 'root', 'podman') for g in groups)


def owner(name):
    known = account(name)
    ok = known is not None and known.pw_uid != 0 and not member_of_docker(name)
    say(ok, f'账户 {name}', f'uid {known.pw_uid}' if known else '不存在',
        '运行 install.sh，并把账户移出 docker 组' if known else '运行 install.sh')
    return ok


def settings(name):
    """The private configuration of a role, or None."""
    path = Path(f'/etc/devdesk/{name}.json')
    try:
        meta = path.lstat()
        value = json.loads(path.read_text())
    except OSError as error:
        say(False, f'配置 {path}', error.strerror, '见部署文档的“编写配置”')
        return None
    except ValueError as error:
        say(False, f'配置 {path}', f'不是 JSON：{error}')
        return None
    private = stat.S_ISREG(meta.st_mode) and meta.st_uid == 0 and not meta.st_mode & 0o077
    say(private, f'配置 {path}', f'{stat.S_IMODE(meta.st_mode):o} uid {meta.st_uid}',
        f'chown root:root {path}; chmod 600 {path}')
    return value if isinstance(value, dict) else {}


def reach(name, url, default):
    try:
        parts = urlsplit(url or '')
        # The name may only be the one on the certificate. The packets go to `hostaddr`.
        target = parse_qs(parts.query).get('hostaddr', [parts.hostname])[0]
        address = (target, parts.port or default)
        with socket.create_connection(address, timeout=3):
            pass
        say(True, name, f'{address[0]}:{address[1]} 可以连接')
    except (OSError, ValueError, TypeError) as error:
        say(False, name, str(error), '检查地址、隧道和防火墙')


def role(name, port):
    print(f'[{name}]')
    known = owner(f'devdesk-{name}')
    shown = unit(f'devdesk@{name}.service', 'LoadState', 'ActiveState', 'TimeoutStopUSec', 'DropInPaths')
    ready = shown.get('LoadState') == 'loaded' and f'devdesk@{name}.service.d/role.conf' in shown.get('DropInPaths', '')
    say(ready, f'单元 devdesk@{name}', shown.get('LoadState', '未知'), '运行 install.sh')
    cfg = settings(name)
    if name == 'control':
        listen((cfg or {}).get('listen', '127.0.0.1'), port, shown.get('ActiveState') == 'active')
    if name in ENGINES:
        engine(name, cfg and (cfg.get('containers') or {}))
    if cfg is None:
        return
    if name == 'agent':
        agent(cfg)
        return
    stop_limit(shown.get('TimeoutStopUSec', ''), cfg)
    reach('数据库', cfg.get('database'), 5432)
    bucket = cfg.get('bucket') or ''
    reach('对象存储', bucket, 443 if bucket.startswith('https') else 80)
    for path in (cfg.get('packages') or {}).values():
        code, out = run('test', '-r', path, account=f'devdesk-{name}') if known else (1, '')
        say(code == 0, f'领域包 {path}', '可读' if code == 0 else f'devdesk-{name} 无法读取', '目录 755，文件 644')
    say((name == 'control') == ('tokens' in cfg), '令牌',
        '已配置' if 'tokens' in cfg else '未配置', '只有 Control 的配置带 tokens')
    say(name == 'adapter' or 'adapter_keys' not in cfg, '目标凭据',
        '已配置' if 'adapter_keys' in cfg else '未配置', '只有 Adapter 的配置带 adapter_keys')


def agent(cfg):
    """The executor checks the rest by itself: its image, Control, and whether the providers can be
    reached. It asks no model."""
    for name in ('database', 'bucket', 'secret', 'tokens', 'adapter_keys'):
        if name in cfg:
            say(False, '最小权限', f'配置带有 {name}', '执行端只访问 Control，不要写数据库和对象存储的凭据')
    limits = [m.get('call_ms', 90000) for m in (cfg.get('models') or {}).values() if isinstance(m, dict)]
    shown = unit('devdesk@agent.service', 'TimeoutStopUSec').get('TimeoutStopUSec', '')
    stop_time(shown, max(limits, default=90000) / 1000 + 30)
    code, out = run('systemd-run', '--quiet', '--pipe', '--wait', '--collect',
                    '--property=User=devdesk-agent', '--property=PrivateTmp=yes',
                    '--property=LoadCredential=cluster:/etc/devdesk/agent.json',
                    '--property=Environment=HOME=/var/lib/devdesk-agent',
                    # `systemd-run` does not know the `%d` of a unit file.
                    '/bin/sh', '-c', 'DEVDESK_CLUSTER_CONFIG=${CREDENTIALS_DIRECTORY}/cluster '
                    f'exec {HOST} --role agent --check', limit=120)
    say(code == 0, '执行端自检', '；'.join(out.splitlines()), '按说明修改 /etc/devdesk/agent.json 或拉取镜像')


def stop_limit(shown, cfg):
    stop_time(shown, (cfg.get('stop_drain_ms', 5000) + cfg.get('stop_grace_ms', 30000)) / 1000 + 10)


def stop_time(shown, need):
    units = {'min': 60, 's': 1}
    limit = sum(int(n) * units[u] for n, u in re.findall(r'(\d+)(min|s)\b', shown))
    say(shown == 'infinity' or limit >= need, '停止时限', shown, f'TimeoutStopSec 至少 {need:.0f} 秒')


def listen(address, port, active):
    try:
        kind = socket.AF_INET6 if ipaddress.ip_address(address).version == 6 else socket.AF_INET
        with socket.socket(kind) as probe:
            probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            probe.bind((address, port))
        say(True, '监听地址', f'{address}:{port} 可用')
    except (OSError, ValueError) as error:
        # The running Control itself holds the port.
        say(active, '监听地址', f'{address}:{port} ' + ('由 Control 使用' if active else str(error)),
            '换用本机地址或空闲端口')


def engine(role, chosen):
    """The rootless engine of a role: what the kernel, the account and the engine itself have to
    offer. `chosen` is `containers` of the configuration, or None without one."""
    name, directory, group, mode = ENGINES[role]
    endpoint = f'/run/{name}/engine.sock'
    code, out = run('podman', '--version')
    say(code == 0 and version(out) >= (4, 3), 'Podman', out, '安装 4.3 或更高版本')
    spaces = read('/proc/sys/user/max_user_namespaces')
    allowed = spaces not in (None, '0') and read('/proc/sys/kernel/unprivileged_userns_clone') != '0'
    say(allowed, '用户命名空间', spaces, 'sysctl user.max_user_namespaces 与 kernel.unprivileged_userns_clone')
    if read('/proc/sys/kernel/apparmor_restrict_unprivileged_userns') == '1':
        say(Path('/etc/apparmor.d/podman').is_file(), 'AppArmor 的 podman 配置', '/etc/apparmor.d/podman',
            '安装发行版的 apparmor 配置，不要全局关闭限制')
    for tool in ('newuidmap', 'newgidmap'):
        path = next((p for p in map(lambda d: Path(d, tool), ('/usr/bin', '/bin')) if p.is_file()), None)
        raised = path and (path.stat().st_mode & stat.S_ISUID or 'security.capability' in os.listxattr(path))
        say(bool(raised), tool, str(path or '未安装'), '安装 uidmap（或 shadow-utils）')
    for file in ('/etc/subuid', '/etc/subgid'):
        rows = [line.split(':') for line in (read(file) or '').splitlines() if line.startswith(name + ':')]
        count = sum(int(row[2]) for row in rows)
        say(count >= 65536, file, f'{name} 有 {count} 个从属编号', '运行 install.sh')
    known = owner(name)
    lingering = Path('/var/lib/systemd/linger', name).exists()
    say(lingering, '开机启动容器运行时', '是' if lingering else '否', f'loginctl enable-linger {name}')
    if not known:
        return
    uid = account(name).pw_uid
    given = read(f'/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/cgroup.controllers') or ''
    say(CONTROLLERS <= set(given.split()), 'cgroup 委派', given or '用户管理器没有运行',
        '为 user@.service 配置 Delegate=cpu memory pids。缺少时处理器无法启动，或没有资源上限')
    if chosen is not None:
        wanted = {'socket': endpoint, 'directory': directory}
        say(chosen == wanted, '配置的 containers', json.dumps(chosen), json.dumps(wanted))
    place(directory, f'devdesk-{role}', group, mode)
    place(f'/run/{name}', name, f'devdesk-{role}', 0o2750)
    answer(role, name, endpoint)


def place(path, user, group, mode):
    try:
        meta = os.lstat(path)
        found = (meta.st_uid, meta.st_gid, stat.S_IMODE(meta.st_mode))
        ok = stat.S_ISDIR(meta.st_mode) and found == (pwd.getpwnam(user).pw_uid, grp.getgrnam(group).gr_gid, mode)
        shown = f'{found[2]:o} uid {found[0]} gid {found[1]}'
    except (OSError, KeyError) as error:
        ok, shown = False, str(error)
    say(ok, f'目录 {path}', shown, f'应为 {user}:{group} {mode:o}，运行 install.sh')


def answer(role, name, endpoint):
    ask = ('podman', '--url', f'unix://{endpoint}')
    code, out = run(*ask, 'info', '--format', '{{.Host.Security.Rootless}} {{.Host.CgroupManager}}', account=f'devdesk-{role}')
    if not say(code == 0 and out == 'true systemd', '容器运行时', out.split('\n')[0],
               f'systemctl --user -M {name}@.host status {name}.socket') or role == 'agent':
        return
    source = read(Path(__file__).with_name('worker-image'))
    code, out = run(*ask, 'image', 'exists', source, account='devdesk-runtime')
    say(code == 0, '处理器镜像', source if code == 0 else out or '本节点没有该镜像', ' '.join((*ask, 'pull', source)))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--role', action='append', choices=ROLES)
    parser.add_argument('--port', type=int, default=9071)
    args = parser.parse_args()
    if platform.system() != 'Linux' or os.geteuid() != 0:
        sys.exit('请在目标 Linux 主机上用 root 运行。检查只读取，不修改任何内容。')
    print('[主机]')
    machine()
    found = [name for name in ROLES if Path(f'/etc/devdesk/{name}.json').exists()]
    for name in args.role or found or ROLES:
        role(name, args.port)
    print(f'\n缺少 {len(missing)} 项：' + '、'.join(missing) if missing else '\n全部满足')
    return 1 if missing else 0


if __name__ == '__main__':
    sys.exit(main())
