# Control and Adapter, and a Runtime for WebAssembly packages. The image has no container engine:
# ESM handlers need the systemd deployment (docs/runtime/deployment.md).
#   docker build -f UNPACKED_RELEASE/scripts/domain/deploy/image/Dockerfile -t devdesk-host:VERSION UNPACKED_RELEASE
FROM docker.io/library/debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && apt-get clean \
 && find /var/lib/apt/lists /var/log -type f -delete \
 && find / -xdev -perm /6000 -type f -exec chmod a-s {} +
COPY --chmod=0755 devdesk-host /usr/local/bin/devdesk-host
USER 65532:65532
WORKDIR /tmp
# The deployment mounts its configuration here: a file of user 65532 that nobody else may read.
ENV DEVDESK_CLUSTER_CONFIG=/run/devdesk/cluster.json
STOPSIGNAL SIGTERM
ENTRYPOINT ["devdesk-host"]
CMD ["--role", "control", "--port", "9071"]
