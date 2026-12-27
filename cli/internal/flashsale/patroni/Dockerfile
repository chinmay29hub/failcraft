# Patroni on the pinned Postgres image (keep this FROM line equal to the "postgres" ref in internal/images/images.json).
FROM docker.io/library/postgres:18@sha256:64c8b0d31e4ab6ea665e8426ea406a94bf52de3c05b3a4a8bf713704eefa9328
USER root
RUN apt-get update \
 && apt-get install -y --no-install-recommends python3 python3-venv \
 && rm -rf /var/lib/apt/lists/* \
 && python3 -m venv /opt/patroni \
 && /opt/patroni/bin/pip install --no-cache-dir "patroni[etcd3]==4.1.1" "psycopg[binary]==3.3.11" \
 && /opt/patroni/bin/patroni --version
ENV PATH=/opt/patroni/bin:$PATH
USER postgres
ENTRYPOINT ["patroni"]
