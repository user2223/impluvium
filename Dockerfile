# Server image. There is no "# syntax" line: the Dockerfile frontend built into the
# pinned BuildKit is used.
#
# Base image defaults mirror the digest pins in tools/ci/versions.env.
# All stages use Debian trixie, so the glibc of the build stages matches the runtime.
# The Rust version must match rust-toolchain.toml.
ARG NODE_BASE_IMAGE=node:24-trixie-slim@sha256:54f84b4cf8432b21aaffd5d3ce8d41e12cea0d10d33c09d2f3c9879d49d6b446
ARG RUST_BUILD_IMAGE=rust:1.99.1-slim-trixie@sha256:b8e062b1c3a80183df83d9ba187cadd2b5ab84bc78d453dbfeb2fccd5f982247
ARG IMPLUVIUM_DEBIAN_BASE_IMAGE=debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
ARG IMPLUVIUM_GIT_REF=unknown

### Leak check of the build context. CI builds this target on its own, with a planted
### server/.env; the image build does not use it.
FROM ${NODE_BASE_IMAGE} AS context-audit
COPY . /ctx
RUN found="$(find /ctx -name '.env*' -print)"; \
    if [ -e /ctx/server/.env ] || [ -n "$found" ]; then \
      echo "context-audit: FAIL: .env files in the build context:"; echo "$found"; exit 1; \
    fi; \
    echo "context-audit: OK: no .env files in the build context"

### The build context (an allow-list, see .dockerignore) with pnpm from corepack
FROM ${NODE_BASE_IMAGE} AS node-base
ENV PNPM_HOME="/pnpm"
ENV PATH="$PNPM_HOME:$PATH"
## prevent prompt to download
ENV COREPACK_ENABLE_DOWNLOAD_PROMPT=0
RUN corepack enable
WORKDIR /app
COPY . .
## fetch the pnpm version named in package.json once, then stay offline
RUN corepack pack
ENV COREPACK_ENABLE_NETWORK=0

### Prisma CLI for the runtime image: a self-contained node_modules with exactly the
### versions that the lock file records for server/prisma-cli
FROM node-base AS prisma-cli
## openssl lets Prisma detect libssl 3 and load the debian-openssl-3.0.x schema engine;
## python3 runs the lock file comparison.
RUN apt-get update && apt-get install -y --no-install-recommends \
    openssl \
    ca-certificates \
    python3-minimal \
    && rm -rf /var/lib/apt/lists/*
## The package store goes into the package's own node_modules (pnpm links relatively
## inside it), so that directory works on its own wherever it is copied. Without
## hoist-workspace-packages=false, pnpm would also link prisma-cli itself into
## .pnpm/node_modules, pointing back at the package directory (a link cycle in /app).
RUN pnpm install --frozen-lockfile --prod --filter "{./server/prisma-cli}" --fail-if-no-match \
    --virtual-store-dir server/prisma-cli/node_modules/.pnpm \
    --config.hoist-workspace-packages=false
RUN python3 -I server/prisma-cli/check-install.py pnpm-lock.yaml server/prisma-cli
## loads the schema engine now, at build time
RUN cd server/prisma-cli \
    && ./node_modules/.bin/prisma version | tee /tmp/prisma-version \
    && grep -q 'schema-engine-debian-openssl-3.0.x' /tmp/prisma-version

### Install the server's dependencies once
FROM node-base AS deps
## Only the server and its workspace dependencies (its Nuxt layer). The directory filter
## also selects the nested package server/prisma-cli (same lock file, not copied into the
## runtime image). The desktop projects are not in the build context.
RUN pnpm install --frozen-lockfile --ignore-scripts --filter "{./server}..." --fail-if-no-match

### Build torrential
FROM ${RUST_BUILD_IMAGE} AS torrential-build
## Use the image's toolchain instead of rust-toolchain.toml (which is not in the
## build context and would also install rustfmt and clippy).
ENV RUSTUP_TOOLCHAIN=1.99.1
## libarchive-dev + pkg-config let libarchive3-sys link libarchive dynamically (glibc).
## protobuf-compiler is kept for parity (torrential's build.rs uses a vendored protoc).
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
    libarchive-dev \
    protobuf-compiler \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /build
## The whole build context in one step (each COPY is slow under rootless BuildKit).
## Cargo loads every workspace member, so the desktop crates are needed as well (the
## context holds only their manifests and sources), but only torrential and its
## dependencies are built.
COPY . .
RUN cargo build --release --locked -p torrential

### Common settings for the two web builds
FROM deps AS web-build

ENV NODE_ENV=production
ENV NUXT_TELEMETRY_DISABLED=1

ARG IMPLUVIUM_VERSION
RUN version="$(node tools/packaging/version.mjs --root .)" \
    && { test "$IMPLUVIUM_VERSION" = "$version" || { echo "Set IMPLUVIUM_VERSION to $version" >&2; exit 1; }; }
## The build context has no .git directory, so the git ref must be passed in
## (CI passes the commit); without it the build reports "unknown".
ARG IMPLUVIUM_GIT_REF

### Build the Nuxt app and collect the runtime files under /rootfs
FROM web-build AS build-system
RUN pnpm -C server run postinstall && pnpm -C server run build
RUN mkdir -p /rootfs/app \
    && cp -a server/.output/server /rootfs/app/app \
    && cp -a server/prisma /rootfs/app/prisma \
    && cp -a server/prisma.config.ts /rootfs/app/ \
    && cp -a server/build /rootfs/app/startup \
    && cp -a server/build/nginx.conf /rootfs/nginx.conf

### Runtime: the plain Node image plus the files copied below, no build context
FROM ${NODE_BASE_IMAGE} AS legacy-runtime

ENV NODE_ENV=production
ENV NUXT_TELEMETRY_DISABLED=1

## runtime deps:
##  - libarchive13t64: torrential links libarchive dynamically (glibc build)
##  - 7zip: kept for parity with the previous image (no code calls a 7z program)
##  - nginx: front-end proxy
##  - openssl + ca-certificates: required by Prisma's schema engine on Debian
RUN apt-get update && apt-get install -y --no-install-recommends \
    libarchive13t64 \
    7zip \
    nginx \
    openssl \
    ca-certificates \
    && rm -rf /var/lib/apt/lists/*

## /app holds the Nuxt output (app), the Prisma schema, migrations and configuration
## (prisma, prisma.config.ts), launch.sh (startup) and the Prisma CLI (node_modules; it
## also provides dotenv and prisma/config for prisma.config.ts).
## The server starts torrential from ../torrential (a source checkout), from a
## `torrential` entry in the working directory, from TORRENTIAL_PATH or from PATH.
## Neither /torrential nor /app/torrential exists here, so /usr/bin/torrential is used.
WORKDIR /app
COPY --from=build-system /rootfs/ /
COPY --from=prisma-cli /app/server/prisma-cli/node_modules ./node_modules
COPY --from=torrential-build /build/target/release/torrential /usr/bin/

ENV LIBRARY="/library"
ENV DATA="/data"
ENV NGINX_CONFIG="/nginx.conf"
# Nuxt's port
ENV PORT=4000

CMD ["sh", "-c", "node /app/app/server/index.mjs --check-static-output && exec sh /app/startup/launch.sh"]

FROM ${RUST_BUILD_IMAGE} AS rust-build
ENV RUSTUP_TOOLCHAIN=1.99.1
WORKDIR /build
COPY . .
## The server names its revision in `GET /api/v1`, which the footer shows.
ARG IMPLUVIUM_GIT_REF
RUN SQLX_OFFLINE=true cargo build --release --locked -p server-bin --bin impluvium-server

FROM ${IMPLUVIUM_DEBIAN_BASE_IMAGE} AS rust-runtime
ARG IMPLUVIUM_VERSION
ARG IMPLUVIUM_GIT_REF
LABEL org.opencontainers.image.version="${IMPLUVIUM_VERSION}" \
      org.opencontainers.image.source="https://github.com/user2223/impluvium" \
      org.opencontainers.image.revision="${IMPLUVIUM_GIT_REF}"

# APT checks each package's SHA-256 against metadata signed by the pinned key.
# Keep the PGDG package versions explicit and let APT install the library closure.
RUN --mount=type=bind,source=tools/ci,target=/tmp/ci \
    . /tmp/ci/versions.env \
    && apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates "tini=${TRIXIE_TINI_VERSION}" curl \
    && sh /tmp/ci/fetch-tool.sh PGDG_SIGNER /tmp/pgdg.asc \
    && chmod 0644 /tmp/pgdg.asc \
    && printf '%s\n' \
        'deb [signed-by=/tmp/pgdg.asc] https://apt.postgresql.org/pub/repos/apt trixie-pgdg main 18' \
        'deb [signed-by=/tmp/pgdg.asc] https://apt-archive.postgresql.org/pub/repos/apt trixie-pgdg-archive main' \
        > /etc/apt/sources.list.d/pgdg.list \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
        "postgresql-client-18=${TRIXIE_POSTGRESQL_18_VERSION}" \
        "libpq5=${TRIXIE_POSTGRESQL_18_VERSION}" \
        "postgresql-client-common=${TRIXIE_POSTGRESQL_COMMON_VERSION}" \
    && apt-get purge -y --auto-remove curl \
    && rm -rf /var/lib/apt/lists/* /tmp/pgdg.asc /etc/apt/sources.list.d/pgdg.list \
    && groupadd --gid 10001 impluvium \
    && useradd --uid 10001 --gid 10001 --no-create-home --shell /usr/sbin/nologin impluvium \
    && install -d -m 0700 -o 10001 -g 10001 /data \
    && install -d -m 0755 /library \
    && ln -s /usr/lib/postgresql/18/bin/pg_dump /usr/local/bin/pg_dump \
    && ln -s /usr/lib/postgresql/18/bin/pg_restore /usr/local/bin/pg_restore

COPY --from=rust-build /build/target/release/impluvium-server /usr/local/bin/impluvium-server
# The web build also generates the SPA on its own, without the inherited Nitro backend.
COPY --from=build-system /app/server/.output/spa/public/ /app/spa/
WORKDIR /app
ENV IMPLUVIUM_DATA_DIR=/data \
    IMPLUVIUM_LIBRARY_DIR=/library \
    IMPLUVIUM_SPA_DIR=/app/spa \
    IMPLUVIUM_LISTEN=0.0.0.0:8080
EXPOSE 8080
USER 10001:10001
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --retries=3 CMD ["/usr/local/bin/impluvium-server", "healthcheck"]
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/impluvium-server"]
CMD ["start"]

FROM rust-runtime AS runtime
