#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 the impluvium contributors
# SPDX-License-Identifier: 0BSD
set -euo pipefail

# Run in the Linux build container. No container engine or socket is needed.
# Downloads are build tools outside the source tree, never vendored material.
destination="${1:?usage: prepare-proxies.sh ABSOLUTE_OUTPUT_DIRECTORY}"
test "${destination:0:1}" = /
test "$(uname -m)" = x86_64
mkdir -p "$destination/bin" "$destination/build"
cd "$destination/build"

curl --fail --silent --show-error --location --retry 3 \
  https://github.com/caddyserver/caddy/releases/download/v2.10.2/caddy_2.10.2_linux_amd64.tar.gz \
  --output caddy.tar.gz
echo '747df7ee74de188485157a383633a1a963fd9233b71fbb4a69ddcbcc589ce4e2cc82dacf5dbbe136cb51d17e14c59daeb5d9bc92487610b0f3b93680b2646546  caddy.tar.gz' | sha512sum --check -
tar -xzf caddy.tar.gz -C "$destination/bin" caddy

curl --fail --silent --show-error --location --retry 3 \
  https://nginx.org/download/nginx-1.28.0.tar.gz --output nginx.tar.gz
echo 'c6b5c6b086c0df9d3ca3ff5e084c1d0ef909e6038279c71c1c3e985f576ff76a  nginx.tar.gz' | sha256sum --check -
tar -xzf nginx.tar.gz
cd nginx-1.28.0
# Build one checksum-pinned binary against the job's OpenSSL. Avoid optional
# rewrite/compression modules and their otherwise unnecessary dependencies.
./configure --prefix="$destination/nginx" --with-http_ssl_module --with-http_v2_module \
  --without-http_rewrite_module --without-http_gzip_module --without-http_auth_basic_module
make -j2
install -m 0755 objs/nginx "$destination/bin/nginx"
"$destination/bin/caddy" version
"$destination/bin/nginx" -V
