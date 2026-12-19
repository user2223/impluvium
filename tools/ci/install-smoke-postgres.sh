#!/usr/bin/env bash
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
. "${0%/*}/versions.env"
key="$(mktemp)"
trap 'rm -f "$key"' EXIT
sh "${0%/*}/fetch-tool.sh" PGDG_SIGNER "$key"
install -D -m 0644 "$key" /usr/share/keyrings/impluvium-pgdg.asc
printf '%s\n' \
  'deb [signed-by=/usr/share/keyrings/impluvium-pgdg.asc] https://apt.postgresql.org/pub/repos/apt noble-pgdg main 18' \
  'deb [signed-by=/usr/share/keyrings/impluvium-pgdg.asc] https://apt-archive.postgresql.org/pub/repos/apt noble-pgdg-archive main' \
  > /etc/apt/sources.list.d/impluvium-pgdg.list

# APT verifies the SHA-256 of each package using the signed repository metadata.
# Disable the package postinst's default cluster before installing any server.
apt-get update -qq
apt-get install -y --no-install-recommends \
  "locales=${NOBLE_LOCALES_VERSION}" \
  "postgresql-common=${NOBLE_POSTGRESQL_COMMON_VERSION}" "postgresql-client-common=${NOBLE_POSTGRESQL_COMMON_VERSION}" \
  "libpq5=${NOBLE_POSTGRESQL_18_VERSION}"
localedef -i en_US -f UTF-8 en_US.utf8
echo 'create_main_cluster = false' >> /etc/postgresql-common/createcluster.conf
apt-get install -y --no-install-recommends \
  "postgresql-16=${NOBLE_POSTGRESQL_16_VERSION}" "postgresql-client-16=${NOBLE_POSTGRESQL_16_VERSION}" \
  "postgresql-17=${NOBLE_POSTGRESQL_17_VERSION}" "postgresql-client-17=${NOBLE_POSTGRESQL_17_VERSION}" \
  "postgresql-18=${NOBLE_POSTGRESQL_18_VERSION}" "postgresql-client-18=${NOBLE_POSTGRESQL_18_VERSION}"
