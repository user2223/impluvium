# Starting the server

`impluvium-server start` runs the server. It reads its settings from the environment (see
[Configuration](configuration.md)) and checks everything it depends on before it listens. Any failed check
ends the process with a message that names the cause and holds no secret. Nothing listens until all checks
have passed.

For container deployments, see [Server image](image.md) for the port `8080` mapping, UID/GID `10001:10001`
and bind-mount preparation. The container starts directly as that user. Prepare ownership and permissions
before starting it, including after a restore.

## The order of the start

1. **Configuration.** The same checks as `impluvium-server config check`.
2. **Web application.** `IMPLUVIUM_SPA_DIR` is required: the server does not start without a web application.
   The directory must hold the built web application and its manifest `csp-hashes.json`. Every file must be a
   plain file (no links) and must match the manifest in size and SHA-256, no file may be missing or extra, and
   the inline scripts of the HTML files must match the hashes in the manifest. Every HTML file is served with the policy of `index.html`, so an HTML file may use only inline scripts that
   `index.html` also has. The application may be at most
   256 MiB in total and 32 MiB per file. The server reads all files into memory during this check and serves
   exactly those bytes; changing the directory afterwards has no effect until the next start. The hashes of
   `index.html` go into the content security policy of the page.
   Right after it, the optional emoji pictures. When `IMPLUVIUM_EMOJI_DIR` is set, the directory must hold only plain files
   named `<code point>.svg`, where the code point is one to twelve lowercase hexadecimal numbers of up to six
   digits joined by `-`, such as `1f600.svg` or `1f1e9-1f1ea.svg`. Links, subdirectories, other names, files
   that are not UTF-8 text containing an `<svg` element, files over 256 KiB, more than 20000 files and more than 64 MiB in total are
   refused. The server reads the files into memory and serves exactly those bytes. Without the setting the
   emoji route knows no pictures and answers `404`.
3. **Data directory.** It must exist, belong to the effective UID running the server, allow its owner to
   write and search it, and must not be writable by its group or by others. The mount must be writable.
   The server takes an exclusive lock on `.impluvium-lock` before checking file creation, removal and
   writing. It keeps the lock as long as it runs. See [DATA ownership](#data-ownership).
4. **PostgreSQL version.** PostgreSQL 16, 17 and 18 are supported. An older major version is refused; a newer
   one starts with a warning.
5. **Database start guard.** The server takes the database lock and checks the migration history, collation
   and instance binding. It makes the backup before pending migrations, applies them and, on the first
   start, initialises the instance. See [Upgrades](upgrades.md) and [Backups](backup.md).
6. **Connection pool,** sized by `IMPLUVIUM_DB_POOL_MAX` and `IMPLUVIUM_DB_TIMEOUT_SECS`.
7. **Listener.** The server binds `IMPLUVIUM_LISTEN` (default `127.0.0.1:8080`; a container needs an address
   other than loopback) and answers requests. `GET /api/health/ready` returns `200` from this point on. The
   [background jobs](#background-jobs) start as well. Without an administrator, the log shows the address for
   the [setup](#the-first-administrator).

## What a refusal means

| Message | Meaning and remedy |
|---|---|
| `another server uses this data directory` | Another process holds `.impluvium-lock` in this data directory. Stop it or use another directory. |
| `another server owns this database` | Another server holds the lock of this database. Each database has at most one server. |
| `the data directory is not owned by the user running the server` | Change the owner or run the server as the owner. |
| `the data directory is not writable and searchable by its owner` | Give the owner write and search permissions and make the DATA mount writable. |
| `the data directory can be written by its group or by other users` | Remove those rights, for example `chmod go-w`. |
| `PostgreSQL N is not supported` | Upgrade PostgreSQL to version 16 or newer. |
| `the database must use UTF8 and the libc en_US.utf8 locale` | Provision a database with the settings below. |
| `the database collation version does not match the installed version` | Rebuild affected indexes before refreshing the recorded version. |
| `development baseline N was replaced` | Create a fresh instance with an empty database and DATA directory. Keep the matching database and DATA of the earlier development instance together. |
| `foreign database or foreign data directory` and the other identity messages | Database, data directory and instance key do not belong together, for example after restoring only one of them. Nothing was changed. Restore the matching parts. |
| `empty database with existing data directory` | The database is empty but the data directory has data. If you restored the data directory and want to use a new database with it, see below. |
| `IMPLUVIUM_SPA_DIR is required to start` | The setting is missing. Point it at the built web application. |
| `IMPLUVIUM_SPA_DIR: ...` | The web application directory is missing, does not match its manifest, or exceeds a size limit. Rebuild or redeploy it. |
| `IMPLUVIUM_EMOJI_DIR: ...` | The emoji directory is missing, holds something other than plain `<code point>.svg` files, or exceeds a limit. |
| `cannot listen on the configured address` | The address in `IMPLUVIUM_LISTEN` is in use or not available on this machine. |

## Database collation

The PostgreSQL host needs the libc locale `en_US.utf8`. The alias `en_US.UTF-8` also works.
Create the empty database using UTF8 and that locale for both sorting and character classification.

```sh
createdb --template=template0 --encoding=UTF8 --locale-provider=libc --locale=en_US.utf8 impluvium
```

Before changing the provider's library version, plan a maintenance window and check for ordering
changes. With writers stopped, rebuild the affected indexes before running
`ALTER DATABASE impluvium REFRESH COLLATION VERSION`. Other glibc versions are accepted with a
warning that sorting has not been verified against glibc 2.41, and a mismatch between the installed
and recorded versions stops startup until affected indexes are rebuilt and the recorded version is
refreshed.

## DATA ownership

Create `IMPLUVIUM_DATA_DIR` before starting the server. Give the directory and its existing contents to the
effective UID/GID of the server process and use mode `0700` for the directory. For a deployment running as
`10001:10001`, for example:

```sh
install -d -m 0700 -o 10001 -g 10001 /srv/impluvium/data
# For an existing directory, while the server is stopped:
chown -R 10001:10001 /srv/impluvium/data
chmod 0700 /srv/impluvium/data
```

The directory owner must match the process's effective UID. Its group need not match the process's GID;
giving both to the deployment identity is the recommended setup. With a bind mount or user namespaces,
use the host ownership that maps to the UID/GID inside the container. Ensure the mount is writable and
that ACLs permit file creation and removal. The server never repairs ownership or permissions.
If the server cannot open an existing `.impluvium-lock`, check that the same user owns the file and can
read and write it. Use mode `0600` for that file.

A startup failure identifies the configured directory, the effective UID/GID and an ownership or mount
remedy. Text output quotes the path; JSON logs put it in `data_directory`. This explicitly configured
path is intentionally visible even though other paths are redacted from logs. DATA checks run before
any database connection or migration.

## Readiness healthcheck

Run the probe in the same environment and network namespace as the server:

```sh
impluvium-server healthcheck
```

It sends `GET /api/health/ready` directly to `IMPLUVIUM_LISTEN`, using the same setting, default
(`127.0.0.1:8080`) and validation as `start`. An unspecified IPv4 listener (`0.0.0.0:8080`) is probed at
`127.0.0.1:8080`; an unspecified IPv6 listener (`[::]:8080`) is probed at `[::1]:8080`. The configured port
is preserved, and a specific listen address is used as configured. It uses plain HTTP without a proxy,
TLS, redirects or authentication, and needs no database credentials or secret files.

Only a final HTTP `200` succeeds, with exit code 0 and no output. Any other final status, including
readiness `503`, makes the command exit with code 1 and a one-line reason on standard error. An invalid
response, a refused connection or a timeout produces the same exit code. Connecting, sending the
request and reading the response headers share a two-second total
deadline; at most 8 KiB of response headers are read. The body is not needed. Give the supervisor a
timeout longer than two seconds and a startup grace period for migrations and initialisation.

## What the web application serves

The server answers every request that is not an API route with the web application:

- A file of the application is served as it is. Its media type follows the file extension.
- `/api` and `/depot` with everything below them, and the server routes `/auth/oidc`, `/auth/signout` and
  `/auth/callback/oidc`, are never answered with a page. A request that no route takes gets the JSON error
  answer `404`. The browser pages below `/auth`, such as `/auth/signin`, are part of the application.
- A missing file below `/_nuxt/`, `/_fonts/`, `/fonts/` or `/wallpapers/`, or with the extension of an asset
  such as `.js`, `.css`, `.png` or `.woff2` (in any letter case), is a `404`. The paths of the application's own
  pages, including those with a dot in them, get the page shell `index.html` with status `200`.
- A path that is ambiguous is refused with `400`: a `..` segment, a percent escape that is itself encoded,
  an encoded `/` or `\`, `;`, and control characters. Empty and `.` segments and the query are ignored. The
  server decodes each segment once and uses the same result to decide and to find the file.
- Only `GET` and `HEAD` are answered; any other method gets `405`. Range requests are not supported.

Caching: files below `/_nuxt/` whose name carries a content hash are sent with
`Cache-Control: public, max-age=31536000, immutable`. Everything else, the page shell included, is sent with
`Cache-Control: no-cache` and must be revalidated. Every file carries an `ETag` (the SHA-256 digest of the bytes
sent), so a revalidation with `If-None-Match` is answered with `304`.

Compression: when the directory holds a precompressed sibling of a file (`file.js.br` or `file.js.gz`) and the
client accepts that encoding in `Accept-Encoding`, the server sends the sibling with the matching
`Content-Encoding`, preferring Brotli over gzip at equal quality. The server does not compress anything itself:
without siblings it sends the file as it is. Every file answer carries `Vary: Accept-Encoding`. The siblings are
never served under their own names.

The page shell and other HTML files carry a content security policy that allows only scripts from the same
origin and the inline scripts listed in the manifest. Other files carry a policy that allows nothing.

## A new database for an existing data directory

If you restore the data directory (with its instance key) but start with an empty database, the server refuses
by default. To bind the empty database to the existing data directory, set `IMPLUVIUM_ACCEPT_NEW_DATABASE` to
the instance identifier of the data directory. The identifier is the line `id ...` in the file
`.impluvium-instance` in the data directory. The server then initialises the database for that instance,
keeps the instance key, and logs what this means at warn level. Remove the setting after the start: it is
ignored in every other situation, and a different identifier is refused.

## Reattaching after a restart

A restart needs no setting. When data directory, database and instance key match, the server starts as a
normal start, applying pending migrations after the backup. An interrupted first start continues where it
stopped.

## The first administrator

As long as there is no administrator, every start writes a line like this to the log:

```text
warn there is no administrator yet; open this address to create one: https://games.example.test/setup#code=…
```

Open the address and fill in the form. You are then signed in. The code works once and only until the next
start. Whoever can read the log can use it, so create the account soon after the first start. A browser that
has the server open under another address than `IMPLUVIUM_EXTERNAL_URL` cannot create an account or sign in;
the page then names the right address.

Signing in is limited to 10 attempts for each address and 50 for each account. Used attempts come back one by
one, and right ones do not count. Addresses in private networks only have the limit for each address. A
restart clears both limits. For a forgotten password see [Accounts](accounts.md#a-forgotten-password).

If the log says that all visitors behind a proxy share one limit, the server cannot see who is behind it. List
the proxy in `IMPLUVIUM_TRUSTED_PROXIES` and let it send `X-Forwarded-For`, as in
[Reverse proxies](reverse-proxy.md).

## Name and logo

An administrator gives the server a name and a logo under **Settings**. The header, the footer and the sign-in page
show both, so everybody who can reach the server sees them.

The logo is a JPEG, PNG or WebP with at most 10 MiB; the server looks at the picture itself, not at its name. A
picture that was uploaded but not saved, and the logo it replaces, are removed by the nightly cleanup, see
[Background jobs](#background-jobs).

## News

After signing in, everybody sees the news. An administrator writes them there with **New article**, in Markdown, and
deletes them on the page of the article. HTML in a text is shown as text, and links that run a script do not work.

The cover follows the same rules as the logo and is only visible to people with an account. The text itself has no
pictures: apart from a few game databases the pages load none from other addresses, and one of this server would go
with the nightly cleanup.

## Stopping

On `SIGTERM` or `SIGINT` the server turns the readiness probe to `503`, stops accepting connections and gives
requests in progress up to 30 seconds. It then closes the pool and releases the database lock. It does not
wait for background jobs.

## Background jobs

The server does some work by itself. Every job is stored in the database until it has ended, so a stop or a
crash loses none: the next start runs an interrupted job again. After three interruptions it fails instead.
Jobs that ended more than 30 days ago are removed.

| Job | When | What it does |
|---|---|---|
| `cleanup:objects` | daily at 03:00 UTC | Moves pictures, saves and manifests that are older than seven days and that nothing uses to `trash` in DATA, and removes them for good after 14 days there. |
| `cleanup:sessions` | daily at 03:00 UTC | Removes sessions that have ended, and invitations that have run out. |

If the server was off at that time, it catches up once, about ten minutes after the start.

The administration shows the jobs with their logs under **Tasks**, follows them live and starts one by hand. The log of the server
has the result as well. Two results need attention:

- `Files are missing`: objects have lost their files. Restore `objects` and `trash` from a [backup](backup.md).
- `The cleanup needs a confirmation`: more than 50 objects and more than a fifth of all are unused, so nothing
  was moved. If that is right, open the task and choose **Clean up anyway**. This counts once.

## Losing the database lock

The server checks every five seconds that its database session still holds the lock. If the session is lost,
for example because PostgreSQL restarted or an administrator terminated the connection, another server could
take over. The server then turns the readiness probe to `503` at once, stops accepting connections, gives requests
in progress the usual 30 seconds and exits with code 3. It does not try to release the lock, which is gone.
Start it again, or let your supervisor restart it.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Stopped by a signal; requests in progress finished in time. |
| 1 | A check failed, the start was refused, or the server failed. |
| 3 | The database lock was lost while serving. |
| 4 | Stopped by a signal, but a request was still running when the 30 seconds ran out. |

## Routes under `/auth`, the emoji route and the flags

- `GET /auth/callback/oidc` answers `307 Temporary Redirect` to `/api/v1/auth/oidc/callback` and appends the
  query string exactly as it arrived, byte for byte; an empty query is dropped. It is the address that
  single sign-on providers were registered with before the API moved. The answer is never cached.
- `GET /auth/oidc` and `GET /auth/signout` exist so that they never get the page shell. They are not
  implemented yet and answer with the API error `not_implemented` (`501`); `GET /auth/signout` changes nothing.
  Other methods on the three routes get `405`.
- `GET /api/v1/emoji/{codepoint}` serves one emoji picture to callers with the right `emoji:read`: the roles
  user and admin have it, an API token needs it explicitly and its owner must still hold it, and a session
  that has not finished its second factor is refused. Earlier versions allowed only administrators and the
  setup. The code point must follow the grammar above (otherwise `400`); an unknown one is `404`.
  The picture is `image/svg+xml`, cached privately for a year.
- The flags of the language selection are not served by the emoji route. The web application ships them as
  static files at `/flags/<code point>.svg`, copied by the build from the emoji package for exactly the
  supported languages, so they load without signing in, also on the setup page.
