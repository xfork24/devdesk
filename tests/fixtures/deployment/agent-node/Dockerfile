# A machine for tests: systemd and the packages that docs/runtime/deployment.md asks for, and
# nothing of DevDesk. runtime_executor_nodes.py installs the release into it.
FROM docker.io/library/debian:trixie-slim
RUN apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    systemd systemd-sysv systemd-container dbus dbus-user-session podman uidmap passt crun \
    curl ca-certificates python3 procps \
 && apt-get clean \
 && find /var/lib/apt/lists -type f -delete \
 && systemctl mask systemd-networkd systemd-resolved getty.target console-getty.service \
 && systemctl set-default multi-user.target
STOPSIGNAL SIGRTMIN+3
# The kernel of a real machine shares its mounts, and systemd passes credentials to its units that way.
CMD ["/bin/sh", "-c", "mount --make-rshared / && exec /sbin/init"]
