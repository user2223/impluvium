#!/usr/bin/env bash
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
key="$(mktemp)"
trap 'rm -f "$key"' EXIT
curl -fsSLo "$key" --max-time 30 https://www.postgresql.org/media/keys/ACCC4CF8.asc
echo "0144068502a1eddd2a0280ede10ef607d1ec592ce819940991203941564e8e76  $key" | sha256sum -c -
install -D -m 0644 "$key" /usr/share/keyrings/impluvium-pgdg.asc
printf '%s\n' \
  'deb [signed-by=/usr/share/keyrings/impluvium-pgdg.asc] https://apt.postgresql.org/pub/repos/apt noble-pgdg main 18' \
  'deb [signed-by=/usr/share/keyrings/impluvium-pgdg.asc] https://apt-archive.postgresql.org/pub/repos/apt noble-pgdg-archive main' \
  > /etc/apt/sources.list.d/impluvium-pgdg.list

# APT verifies the SHA-256 of each package using the signed repository metadata.
# Disable the package postinst's default cluster before installing any server.
apt-get update -qq
apt-get install -y --no-install-recommends \
  postgresql-common=295.pgdg24.04+1 postgresql-client-common=295.pgdg24.04+1 libpq5=18.7-1.pgdg24.04+2
echo 'create_main_cluster = false' >> /etc/postgresql-common/createcluster.conf
apt-get install -y --no-install-recommends \
  postgresql-16=16.16-1.pgdg24.04+1 postgresql-client-16=16.16-1.pgdg24.04+1 \
  postgresql-17=17.12-1.pgdg24.04+1 postgresql-client-17=17.12-1.pgdg24.04+1 \
  postgresql-18=18.7-1.pgdg24.04+2 postgresql-client-18=18.7-1.pgdg24.04+2
