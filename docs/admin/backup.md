# Backups

A backup set keeps the PostgreSQL database and the server-managed files from one stopped instance together.

## The instance key

The server keeps one secret, the **instance key**, in the file `instance.key`
inside its data directory. It is 32 random bytes and the root of every signing
key of the instance: the content signing key and the depot ticket signing keys
are derived from it. Paired devices pin the public content key. If the instance
key is lost, the server can no longer prove that it is the instance the devices
paired with, and every device has to be paired again.

### What to back up

Back up `instance.key` together with the database and the rest of the data
directory, and keep the copy at least as protected as the key itself: anyone who
holds the file can sign as your server. The key is not stored in the database.

### File rules

The server creates the file itself, once, when a new instance is initialised.

- Only the owner may access it: the mode must be exactly `0600` (or `0400` for a
  read-only key), and the file must belong to the user that runs the server.
  Any other mode or owner is rejected and the server does not start.
- It must be a regular file of exactly 32 bytes. Symbolic links, directories,
  truncated, oversized and all-zero files are rejected.
- An existing key is never replaced or repaired. If the file of an existing
  instance is missing, the server refuses to start instead of creating a new
  key. Restore it from the backup.
- Creation is atomic: the key is written to a temporary file next to the
  target, flushed to disk and then linked into place. A crash during creation
  can leave a stale file named `.instance.key.<random>.tmp` in the data
  directory. It is never used as a key and may be deleted.
- The directory must support hard links. The strict file checks are implemented
  for Unix platforms only; the server is supported on Linux.

### Restoring the key

Restore `instance.key` with `chmod 600 instance.key` and the account that runs
the server as its owner, in the same data directory as before. Never copy a key
from another instance to "fix" a start failure: the key must match the database
it was created with.

## Backup sets

A backup set is a directory inside `backups/` in DATA.

| Kind | Name | When it is made |
|---|---|---|
| Manual | `manual-<time>` | When you run `impluvium-server backup` |
| Pre-migration | `pre-<from>-<to>-<time>` | Before recovery and migration of an existing instance |

The time is in UTC (`yyyymmddThhmmssZ`). Sets made in the same second get a numeric suffix as needed.

Each set contains `database.dump` (a full PostgreSQL custom archive), `instance.key`,
`.impluvium-instance`, and the complete DATA trees registered for the source schema and layout.
The current format includes the key, marker, database, `objects` with the files of all stored
objects, and `trash` with the files of unused objects until their final removal. Before any other
managed content is written, its DATA root must be registered for the format. This applies to
server-managed physical version sources and protected import files with their mapping data. The full backup set includes each
registered tree in its entirety, including files without published database records. The database
dump includes file journals and persistent import state when those features are present.
Back up every external read-only library source separately, including when it sits under DATA.
The backup excludes its own output.

The format 2 `manifest.json` records the instance ID, applied migration versions and checksums, DATA
layout, journal format, and the product version that can open a restore of that state. It records
relative paths and types, plus the size in bytes, integer `mtime_ns` (nanoseconds since the Unix
epoch), and SHA-256 for each regular file. A permitted symlink is copied as a link and recorded with
its relative target and the SHA-256 of the raw target bytes. Links must stay within the same
registered root. A link may ascend from its own directory before descending into the target.
External targets are never followed.

Sets use private directories and files (modes `0700` and `0600`). The server reads file size and time
before and after copying, sets the original modification time on the copy, syncs it, and reads back
the size, time and hash before publishing. A time-setting error, rounding, or a mismatch aborts the
set. The server syncs files and directories and publishes the set with an atomic rename. Only use
finished sets at their final paths with a manifest. A failed run keeps previous sets. The next
backup removes stale `.partial-*` directories.

## Making a backup

Stop the server and stop every other writer to its database and DATA. Let outstanding transactions
finish or roll back. Run the command with the server's environment, account and DATA mount.

```text
impluvium-server backup
```

For a Compose deployment, stop the server service, leave PostgreSQL available, and run a one-off
container with the server service's configuration. In this example the Compose service is named
`impluvium`.

```sh
docker compose stop impluvium
docker compose run --rm --no-deps --entrypoint /usr/local/bin/impluvium-server impluvium backup
```

The command takes the exclusive DATA and database instance locks, checks the instance and its
format, and uses the built-in backup in every mode. It prints the new set's name and exits non-zero
on failure. The server image includes both PostgreSQL tools and writes the set as `10001:10001`.
Copy the finished set to protected storage outside DATA.

The PostgreSQL client tools `pg_dump` and `pg_restore` must be on `PATH`. Use a `pg_dump` major
version at least as new as the database server and a compatible `pg_restore`. The built-in backup
checks the archive's table of contents with `pg_restore --list`. The URL can use `sslmode`,
`sslrootcert`, `sslcert`, `sslkey`, `host`, `application_name`, and `connect_timeout`. Include the
host, port, user, and database in the URL. The backup refuses a URL that relies on ambient
`PGHOST`, `PGHOSTADDR`, `PGPORT`, `PGUSER`, or `PGDATABASE` for one of those values. The tools
receive connection settings through their environment. The backup time limit is
`IMPLUVIUM_BACKUP_TIMEOUT_SECS` (default 3600 seconds).

## Backup before a migration

| `IMPLUVIUM_BACKUP_MODE` | What happens before recovery |
|---|---|
| `auto` (default) | The server writes and verifies a complete set. |
| `command` | The server runs the configured program directly, appending a fresh, absolute destination path inside the backup directory as its last argument. The server verifies the set after the program exits successfully. |
| `off` | The server logs that it is skipping the backup. The operator must already have a complete set for this exact state. The startup locks, format checks and recovery still apply. |

After publishing a new pre-migration set, the server retains it and the two newest previous
pre-migration sets. It keeps manual sets.

### Operator command contract

Set `IMPLUVIUM_BACKUP_COMMAND` to a JSON argument array. The server holds both instance locks while
the program runs. The operator must produce a full custom-format dump of the same database,
including all schemas and table data. Use `pg_dump --format=custom` with no exclusions. Copy the
key, marker, and each required DATA root with `cp -a`. Build the set in a sibling temporary
directory, sync its files and directories, then rename it to the supplied path and sync the parent.
Exit successfully only after this finishes. The startup guard independently checks the set.

The command writes the same format 2 manifest as a built-in backup.

- Set `format` to `2`, `kind` to `"pre-migration"`, and `from` and `to` to strings with the last
  applied and last target migration versions.
- Include `created_utc` in UTC as `yyyy-mm-ddThh:mm:ssZ`, `postgres_server_version_num` as an
  integer, and `pg_dump_version` as the first line of `pg_dump --version`.
- Include `instance_id`, integer `layout_version`, integer `journal_format`, and
  `predecessor_version`. For the current development baseline, the layout is `1`, the journal
  format is `0` (no journal), and the compatible product version is `0.1.0-dev.1`. The migration
  checksum identifies the database schema.
- List `migrations` in version order, using objects with integer `version` and lowercase hex
  `checksum` from the applied migration history.
- List every file, directory and permitted symlink under the registered roots, including the roots
  themselves, and the three files `database.dump`, `instance.key` and `.impluvium-instance`, in
  `files`. Each entry has a relative `name` and a `type` of `file`, `directory`, or `symlink`.
  File entries also have integer `size`, integer `mtime_ns`, and lowercase hex `sha256`. Symlink
  entries have `target` and lowercase hex `sha256`. Encode every byte of names and symlink targets
  other than ASCII letters, digits, `/`, `.`, `-`, and `_` as uppercase `%HH`.

The guard requires a complete manifest that matches the locked instance, applied migrations,
and DATA layout. It verifies the listed file hashes and compares the saved sizes and nanosecond
modification times of managed DATA files with their sources. It uses `pg_restore --list` to
read the custom archive's table of contents. The guard does not inspect the dump's database
contents. A successful command exit is required along with these checks.

## Restoring

Use `pg_restore` 18 or the image's own `pg_restore` for backups made with the image, regardless of the database
server version. The image uses `pg_dump` 18 even against PostgreSQL 16. For other backup sets, read
`pg_dump_version` in `manifest.json` and use a `pg_restore` from the same major version or a newer one.

For a format 1 set, follow the backup instructions for the binary that wrote it.

1. Stop the server and every writer to the restore targets. Use an empty database and an empty
   DATA directory on a local filesystem that supports durable file and directory sync, atomic
   rename, and the saved timestamp precision.
2. Compare the SHA-256 of `database.dump` with its manifest entry, then restore the database
   from the chosen set. Use the [database collation required at startup](start.md#database-collation)
   when creating the restore target. Set PostgreSQL connection options through the environment and use
   `--no-owner` unless the original database users exist.

   ```sh
   sha256sum -- "$set/database.dump"
   createdb --template=template0 --encoding=UTF8 --locale-provider=libc --locale=en_US.utf8 impluvium
   pg_restore --no-owner --dbname=impluvium "$set/database.dump"
   ```

   On PostgreSQL 16, a newer client may report an error for `SET transaction_timeout = 0`. Verify
   the restored data and investigate any other restore error before starting the server.
3. Copy the key, marker and each registered DATA root from that same set with `cp -a`. The
   current format has the roots `objects` and `trash`. Without `objects` the pictures, saves and
   screenshots are missing, and only the [nightly cleanup](start.md#background-jobs) notices that. Sets of older
   formats lack one or both directories; leave out what is not there.

   ```sh
   cp -a -- "$set/instance.key" "$set/.impluvium-instance" "$set/objects" "$set/trash" "$data/"
   chmod 600 "$data/instance.key" "$data/.impluvium-instance"
   ```

   Set the restored DATA directory and its contents to the server account's ownership. For a
   container use the ownership that maps to `10001:10001`.
4. Check the restored trees, symlink targets and file hashes against the manifest. For each regular
   file compare size and nanosecond modification time. On Linux, GNU `stat` shows bytes, whole
   epoch seconds and the timestamp with its fractional part.

   ```sh
   find "$data/instance.key" "$data/.impluvium-instance" "$data/objects" \
     "$data/trash" -type f \
     -exec stat --format='%n %s %Y %y' {} + -exec sha256sum {} +
   ```

   Calculate `mtime_ns` as the whole epoch seconds times 1,000,000,000 plus the nine fractional
   digits of `%y`. Compare it and `%s` exactly, including for every file under a registered root.
   Stop the restore if a hash, size or timestamp differs. When the checks pass, sync the restored
   files and directories, for example with `sync -f "$data"` on Linux.
5. Point the server at the restored database and DATA. Use the compatible binary identified by
   `predecessor_version` or a build with a matching recovery adapter. Let it resolve open file
   operations and verify readiness before returning the instance to service.
