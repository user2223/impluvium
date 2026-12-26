# Server image

The default image runs `impluvium-server start` through `tini` as UID/GID `10001:10001`.
It includes the web application, CA certificates and PostgreSQL 18 client tools. The image listens on
port **8080** on all IPv4 interfaces and checks readiness at `GET /api/health/ready`.

```sh
version=$(node tools/packaging/version.mjs --root .)
docker build --build-arg IMPLUVIUM_VERSION="$version" -t impluvium-server .
```

To build the legacy Node server, pass the same build argument and add `--target legacy-runtime`.
The `server-image` CI artifact contains only the smoke-tested OCI archive `server-image.tar`. The separate
`server-image-evidence` artifact holds its `SHA256SUMS` file and the smoke report `evidence.json`.

## Prepare the data directory

Mount writable persistent storage at `/data`. For a new bind mount on a host that uses the same numeric IDs
as the container, create the directory before starting the container.

```sh
sudo install -d -m 0700 -o 10001 -g 10001 /srv/impluvium/data
```

For an existing Rust data directory, such as one restored from a Rust backup, stop the server and take a backup
first. Set the directory and its contents to the image UID/GID and give the directory mode `0700`.

```sh
sudo chown -R 10001:10001 /srv/impluvium/data
sudo chmod 0700 /srv/impluvium/data
```

With rootless containers or user namespace remapping, use the host IDs that map to `10001:10001` inside the
container. Ownership and permission repairs are an administrator responsibility. The process starts unprivileged.
Mount the game library separately at `/library` and give the runtime user read and directory traversal access, see
[The game library](library.md).
A read-only library mount is suitable for startup.

## Configure and start

Set `IMPLUVIUM_EXTERNAL_URL` to the public origin, including the scheme and any port. Set `DATABASE_URL` or
mount a readable secret file and set `DATABASE_URL_FILE` to its path inside the container. The server uses an
external PostgreSQL 16, 17 or 18 database. See [Configuration](configuration.md) for settings and supported URL options.

`IMPLUVIUM_SPA_DIR` is set to `/app/spa` in the image. For example, put `IMPLUVIUM_EXTERNAL_URL` and
`DATABASE_URL` in a private `server.env` file. Use a PostgreSQL host reachable from the server container
on the `impluvium` network.

```sh
docker run -d --name impluvium --network impluvium \
  --env-file server.env \
  --mount type=bind,source=/srv/impluvium/data,target=/data \
  --mount type=bind,source=/srv/impluvium/library,target=/library,readonly \
  impluvium-server
```

List the TLS proxy in `IMPLUVIUM_TRUSTED_PROXIES` as a network, for example `192.0.2.10/32` for one address, and
let it pass on the address of the visitor in `X-Forwarded-For`. Otherwise all
visitors look like one address and share one [limit for signing in](start.md#the-first-administrator).

Connect the TLS proxy to the same container network and forward to `http://impluvium:8080`. For a proxy running
directly on the host, bind the published server port to the host loopback address.

## Switch from the legacy image

Start the new Rust instance with an empty PostgreSQL database and a separate, empty DATA directory. The Rust
start guard refuses a database with the legacy Prisma schema before running migrations. Keep the legacy image
and its configuration with matching backups of its database and DATA for rollback.

Update these settings for the new deployment.

| Legacy name | Current setting |
|---|---|
| `EXTERNAL_URL` | `IMPLUVIUM_EXTERNAL_URL` |
| `DATA` | `IMPLUVIUM_DATA_DIR` (image default `/data`) |
| `LIBRARY` | `IMPLUVIUM_LIBRARY_DIR` (image default `/library`) |
| `PORT` | `IMPLUVIUM_LISTEN` sets the bind address and port. Point the proxy upstream at container port `8080` with the image defaults. |

See [Starting the server](start.md) for startup checks, [Accounts](accounts.md) for passwords,
[Backups](backup.md) for persistent data and [Upgrades](upgrades.md) for rollback.
