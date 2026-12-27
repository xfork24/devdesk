# What an agent of the role `agent` runs in: Pi and Node, no shell tools of ours and no credential.
# The version is the one that the managed Pi of the platform is verified with. Build it with the
# engine of the agents, and name the resulting id in /etc/devdesk/agent.json:
#   docs/runtime/agent-executor.md
FROM docker.io/library/node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f
RUN npm install --global --omit=dev @earendil-works/pi-coding-agent@1.6.0 \
 && npm cache clean --force \
 && find / -xdev -perm /6000 -type f -exec chmod a-s {} +
USER 65534:65534
WORKDIR /work
ENTRYPOINT ["node"]
