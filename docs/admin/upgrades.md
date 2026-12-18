# Upgrades

Migrations only go forward. The server refuses applied migration checksums that differ from the
installed build and schema and DATA layout combinations it cannot recover.

## Before upgrading

Keep the previous binary or image and its configuration. Stop the server and every other writer
to its database and DATA. Let their transactions finish or roll back. Use
[`impluvium-server backup`](backup.md#making-a-backup) to keep a complete set before upgrading, or
retain the complete set the new build publishes before migration in `auto` or `command` mode.

When [switching from the legacy image](image.md#switch-from-the-legacy-image), preserve the legacy
database and DATA together and provision a separate empty database and DATA directory for the new
instance.

## What happens during startup

With the exclusive DATA and database locks held, the server checks the instance, its migration
history, and the DATA layout. When an existing instance has pending migrations, startup uses
[`IMPLUVIUM_BACKUP_MODE`](backup.md#backup-before-a-migration) before changing old state.

- In `auto`, the server publishes a complete set and logs its name.
- In `command`, the server appends a fresh destination path to the configured program's arguments.
  It uses `pg_restore --list` to check that the archive's table of contents is readable. Before
  publishing, it also verifies the set's binding and file inventory and compares managed file
  hashes, sizes and exact modification times with their sources. See the
  [operator command contract](backup.md#operator-command-contract) for what the dump must contain.
- In `off`, the server logs the skip. Have a complete, verified set for the old state before starting.

A failed backup stops startup before recovery or migration. Common causes include missing
PostgreSQL tools, insufficient space, an incomplete operator set, and a backup filesystem that
rounds modification times. After a successful backup or an explicit skip, the server recovers
any open operations using the old format and then applies migrations. It checks the resulting
schema and instance binding before accepting requests. If recovery fails, the completed set
remains available.

## Rolling back

1. Stop the new server and every other writer.
2. [Restore the same pre-upgrade set](backup.md#restoring) into an empty database with `pg_restore`
   and into empty DATA with `cp -a`.
3. Compare file hashes, sizes and nanosecond modification times with the manifest using
   `sha256sum` and `stat`. Check the instance binding and restore DATA ownership and permissions.
   Sync the targets, then start the compatible previous binary or image on the restored instance.

Writes made after the backup point are lost on rollback. Restore any external read-only library
sources from their corresponding backups when needed.
