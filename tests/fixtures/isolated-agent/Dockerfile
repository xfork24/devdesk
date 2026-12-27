ARG BASE=node:24-alpine
FROM ${BASE}
COPY turn.mjs /turn.mjs
USER 65534
ENTRYPOINT ["node", "/turn.mjs"]
