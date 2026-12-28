# PostgreSQL 17 under Patroni, and the etcd it keeps its leader lock in, for runtime_failover.py.
# A test image: one container runs etcd, each of the others Patroni with one PostgreSQL.
FROM postgres:17-alpine AS parts
ARG TARGETARCH
ARG ETCD=v3.6.18
RUN apk add --no-cache py3-pip py3-setuptools py3-wheel
COPY requirements.txt /parts/
# What needs a compiler comes from Alpine in the next stage.
RUN pip install --no-cache-dir --no-deps --no-build-isolation --no-compile --require-hashes \
    --target /opt/patroni -r /parts/requirements.txt
RUN case "$TARGETARCH" in \
      arm64) sum=99804bec39d07ab315e28e37c0428d6da995908d81b8a21a5cfd91b2f3a5c577 ;; \
      amd64) sum=3482439e0971c6f538b477356fc86825c3a792d2a8d5e67b15550b552e35f3cb ;; \
      *) exit 1 ;; esac; \
    name=etcd-$ETCD-linux-$TARGETARCH; \
    wget -qO /tmp/etcd.tar.gz https://github.com/etcd-io/etcd/releases/download/$ETCD/$name.tar.gz \
    && echo "$sum  /tmp/etcd.tar.gz" | sha256sum -c - \
    && tar -xzf /tmp/etcd.tar.gz -C /tmp && install /tmp/$name/etcd /opt/etcd

FROM postgres:17-alpine
RUN apk add --no-cache py3-click py3-dateutil py3-dnspython py3-prettytable py3-psutil \
    py3-psycopg py3-urllib3 py3-yaml
COPY --from=parts /opt/patroni /opt/patroni
COPY --from=parts /opt/etcd /usr/local/bin/etcd
ENV PYTHONPATH=/opt/patroni PATH=/opt/patroni/bin:$PATH
USER postgres
ENTRYPOINT []
CMD ["patroni", "/etc/patroni/patroni.yml"]
