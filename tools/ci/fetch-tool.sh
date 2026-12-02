#!/bin/sh
set -eu

if [ "$#" -ne 2 ]; then
  echo 'Usage: sh tools/ci/fetch-tool.sh NAME DESTINATION' >&2
  exit 2
fi
name=$1
destination=$2
version=
url=
checksum=
while IFS='=' read -r key value || [ -n "$key" ]; do
  case "$key" in
    "${name}_VERSION") version=$value ;;
    "${name}_URL") url=$value ;;
    "${name}_SHA256") checksum=$value ;;
  esac
done < "${0%/*}/versions.env"

case "$version:$url" in
  ?*:https://*"${version}"*) ;;
  *) echo "$name has no pinned HTTPS download" >&2; exit 1 ;;
esac
case "$checksum" in
  *[!0-9a-f]*) checksum= ;;
esac
if [ "${#checksum}" -ne 64 ]; then
  echo "$name has no pinned SHA-256 checksum" >&2
  exit 1
fi

temporary=$(mktemp -- "${destination}.XXXXXX")
trap 'rm -f -- "$temporary"' EXIT
trap 'exit 1' HUP INT TERM
curl -q --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
  --max-time 300 --output "$temporary" -- "$url"
actual=$(sha256sum < "$temporary")
if [ "${actual%% *}" != "$checksum" ]; then
  echo "$name download checksum differs from the pin" >&2
  exit 1
fi
mv -fT -- "$temporary" "$destination"
