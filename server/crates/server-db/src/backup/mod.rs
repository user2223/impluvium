// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Database backups: the standalone backup command and the backup that precedes a migration.
//!
//! Sets live in `<data>/backups/`. Each set contains the PostgreSQL dump, the instance
//! key and marker, and every DATA root registered for the database's format. The manifest binds
//! the set to that format and records its contents. Files and directories are synced before
//! publication under the backup-directory lock.
//!
//! The work with child processes and the filesystem blocks the calling thread. Startup and the
//! standalone command run it before accepting requests.

mod error;
pub(crate) mod files;
mod names;
mod process;
mod tree;
mod url;

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use error::{BackupError, ToolFailure};
pub use names::BackupKind;

use crate::DatabaseUrl;
use crate::instance::read_marker;
use crate::start_guard::compatibility::{Format, hex};
use crate::start_guard::{self, PublicKeys, StartError};
use error::io as io_error;
use process::Deadline;
use tree::{BackupFilesystem, LocalFilesystem};

/// File name of the instance key, in the data directory and in a set.
pub const INSTANCE_KEY_FILE: &str = "instance.key";
/// File name of the data directory marker, in the data directory and in a set.
pub const DATA_MARKER_FILE: &str = ".impluvium-instance";
/// File name of the database dump in a set.
pub const DUMP_FILE: &str = "database.dump";
/// File name of the manifest in a set.
pub const MANIFEST_FILE: &str = files::MANIFEST;

/// Longest accepted time limit.
const MAX_TIMEOUT: Duration = Duration::from_secs(24 * 3600);

/// How a backup is made.
#[derive(Clone, Eq, PartialEq)]
pub enum BackupMode {
    /// The built-in `pg_dump` backup.
    Auto,
    /// The operator's program and arguments, started without a shell.
    Command(Vec<String>),
    /// No backup.
    Off,
}

impl std::fmt::Debug for BackupMode {
    /// Shows the number of arguments of an operator command, never the arguments: they may
    /// carry secrets.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auto => f.write_str("Auto"),
            Self::Command(arguments) => write!(f, "Command(<{} arguments>)", arguments.len()),
            Self::Off => f.write_str("Off"),
        }
    }
}

/// Explicit locations of the PostgreSQL client tools. Without them they are looked up in `PATH`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolPaths {
    pub pg_dump: PathBuf,
    pub pg_restore: PathBuf,
}

/// Everything a backup needs. Fields are checked when the backup starts.
pub struct BackupContext<'a> {
    /// The database to dump. It carries the password and is never shown.
    pub database_url: &'a DatabaseUrl,
    /// The data directory; sets go to `<data_dir>/backups`.
    pub data_dir: &'a Path,
    /// The validated bytes of the instance key, to be copied into the set.
    pub instance_key: &'a [u8; 32],
    pub kind: BackupKind,
    pub mode: BackupMode,
    /// Time limit for the whole backup, from one second to 24 hours; programs still running at
    /// the end are killed.
    pub timeout: Duration,
    /// Where the tools are, or `None` to search `PATH`.
    pub tools: Option<ToolPaths>,
}

/// A finished set.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BackupSet {
    /// Directory name, for example `manual-20261119T120000Z`.
    pub name: String,
    /// Full path of the set.
    pub path: PathBuf,
    /// Older pre-migration sets that retention removed after this one succeeded.
    pub removed: Vec<String>,
    /// Removing an old set failed or the directory could not be read. The new set is complete.
    pub retention_incomplete: bool,
}

/// What [`backup_before_migration`] did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BackupOutcome {
    /// Mode `off`: nothing was backed up. The caller must log this.
    Skipped,
    /// Mode `command`: the operator program produced a verified set.
    Operator(BackupSet),
    /// Mode `auto`: a set was written.
    Created(BackupSet),
}

impl BackupContext<'_> {
    fn validate(&self) -> Result<(), BackupError> {
        if self.timeout.is_zero() || self.timeout > MAX_TIMEOUT {
            return Err(BackupError::InvalidInput(
                "the backup time limit must be between one second and 24 hours",
            ));
        }
        if let BackupMode::Command(arguments) = &self.mode
            && (arguments.is_empty() || arguments.iter().any(|argument| argument.contains('\0')))
        {
            return Err(BackupError::InvalidInput(
                "the operator backup command must be a non-empty list of arguments",
            ));
        }
        Ok(())
    }
}

/// The old instance and format verified under the instance lock.
pub(crate) struct BackupFacts<'a> {
    pub server_version_num: u32,
    pub instance_id: &'a str,
    pub format: &'a Format,
}

/// Checked inputs of a dump run.
struct Prepared {
    environment: Vec<(&'static str, String)>,
    pg_dump: PathBuf,
    pg_restore: PathBuf,
}

fn tool_path(name: &'static str) -> Result<PathBuf, BackupError> {
    process::find_in_path(name).ok_or(BackupError::Tool {
        tool: name,
        reason: ToolFailure::Missing,
    })
}

/// Variables through which libpq (and sqlx) fill in connection parts that the URL leaves out:
/// the part of the URL and the process variables that would supply it.
const AMBIENT: [(&str, &[&str]); 4] = [
    ("PGHOST", &["PGHOST", "PGHOSTADDR"]),
    ("PGPORT", &["PGPORT"]),
    ("PGUSER", &["PGUSER"]),
    ("PGDATABASE", &["PGDATABASE"]),
];

/// The server connects with the process environment filling in what the URL omits, but `pg_dump`
/// runs with a cleared environment and would reach a different database or none. Refuse that
/// instead of guessing.
fn refuse_ambient(
    environment: &[(&'static str, String)],
    lookup: &dyn Fn(&str) -> Option<OsString>,
) -> Result<(), BackupError> {
    for (part, variables) in AMBIENT {
        let in_url = environment.iter().any(|(name, _)| *name == part);
        if !in_url && variables.iter().any(|name| lookup(name).is_some()) {
            return Err(BackupError::Url(
                "connection settings come from PG* environment variables; \
                 put host, port, user and database into the database URL",
            ));
        }
    }
    Ok(())
}

/// Reads one of the libpq variables of [`AMBIENT`] from the process environment.
fn ambient_variable(name: &str) -> Option<OsString> {
    match name {
        "PGHOST" => std::env::var_os("PGHOST"),
        "PGHOSTADDR" => std::env::var_os("PGHOSTADDR"),
        "PGPORT" => std::env::var_os("PGPORT"),
        "PGUSER" => std::env::var_os("PGUSER"),
        "PGDATABASE" => std::env::var_os("PGDATABASE"),
        _ => None,
    }
}

fn prepare(context: &BackupContext<'_>) -> Result<Prepared, BackupError> {
    let environment = url::libpq_environment(context.database_url.expose())?;
    refuse_ambient(&environment, &ambient_variable)?;
    let (pg_dump, pg_restore) = match &context.tools {
        Some(tools) => (tools.pg_dump.clone(), tools.pg_restore.clone()),
        None => (tool_path("pg_dump")?, tool_path("pg_restore")?),
    };
    Ok(Prepared {
        environment,
        pg_dump,
        pg_restore,
    })
}

/// Adds the connection settings to a command. The version probes get them without the password:
/// a client wrapper may pick the binary by host and port.
fn with_connection(
    mut command: std::process::Command,
    prepared: &Prepared,
    password: bool,
) -> std::process::Command {
    for (name, value) in &prepared.environment {
        if password || *name != "PGPASSWORD" {
            command.env(name, value);
        }
    }
    command
}

/// Makes a manual backup under the database instance lock. The caller must also hold the
/// exclusive DATA lock and validate the instance key before calling this function.
pub async fn backup_manual(
    context: &BackupContext<'_>,
    public_keys: &PublicKeys,
) -> Result<BackupSet, StartError> {
    if context.kind != BackupKind::Manual {
        return Err(StartError::Backup(BackupError::InvalidInput(
            "a manual backup needs the manual kind",
        )));
    }
    context.validate().map_err(StartError::Backup)?;
    start_guard::with_backup_instance(
        context,
        public_keys,
        |facts| stage_set(context, facts, SetMode::Automatic, &LocalFilesystem),
        StagedSet::publish,
    )
    .await
}

/// Executes the pre-migration backup mode under the database instance lock. The caller must
/// also hold the exclusive DATA lock. Startup uses the same port under its already-held lock.
pub async fn backup_before_migration(
    context: &BackupContext<'_>,
    public_keys: &PublicKeys,
) -> Result<BackupOutcome, StartError> {
    context.validate().map_err(StartError::Backup)?;
    start_guard::with_backup_instance(
        context,
        public_keys,
        |facts| BACKUP.stage(context, facts),
        StagedBackup::publish,
    )
    .await
}

pub(crate) trait BackupPort: Sync {
    fn stage(
        &self,
        context: &BackupContext<'_>,
        facts: &BackupFacts<'_>,
    ) -> Result<StagedBackup<'_>, BackupError>;
}

struct LocalBackup<'a>(&'a dyn BackupFilesystem);

impl BackupPort for LocalBackup<'_> {
    fn stage(
        &self,
        context: &BackupContext<'_>,
        facts: &BackupFacts<'_>,
    ) -> Result<StagedBackup<'_>, BackupError> {
        if !matches!(context.kind, BackupKind::PreMigration { .. }) {
            return Err(BackupError::InvalidInput(
                "a backup before a migration needs the pre-migration kind",
            ));
        }
        context.validate()?;
        match &context.mode {
            BackupMode::Off => Ok(StagedBackup::Skipped),
            BackupMode::Command(arguments) => {
                stage_set(context, facts, SetMode::Operator(arguments), self.0)
                    .map(StagedBackup::Operator)
            }
            BackupMode::Auto => {
                stage_set(context, facts, SetMode::Automatic, self.0).map(StagedBackup::Automatic)
            }
        }
    }
}

pub(crate) static BACKUP: &dyn BackupPort = &LocalBackup(&LocalFilesystem);

fn run_operator(
    arguments: &[String],
    target: &Path,
    deadline: &Deadline,
) -> Result<(), BackupError> {
    let Some((program, rest)) = arguments.split_first() else {
        return Err(BackupError::InvalidInput(
            "the operator backup command must be a non-empty list of arguments",
        ));
    };
    let mut command = std::process::Command::new(program);
    command
        .args(rest)
        .arg(target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    process::run(command, deadline).map_err(BackupError::Operator)
}

fn tool_failure(tool: &'static str) -> impl FnOnce(ToolFailure) -> BackupError {
    move |reason| BackupError::Tool { tool, reason }
}

enum SetMode<'a> {
    Automatic,
    Operator(&'a [String]),
}

pub(crate) enum StagedBackup<'a> {
    Skipped,
    Operator(StagedSet<'a>),
    Automatic(StagedSet<'a>),
}

impl StagedBackup<'_> {
    pub(crate) fn publish(self) -> Result<BackupOutcome, BackupError> {
        match self {
            Self::Skipped => Ok(BackupOutcome::Skipped),
            Self::Operator(set) => set.publish().map(BackupOutcome::Operator),
            Self::Automatic(set) => set.publish().map(BackupOutcome::Created),
        }
    }
}

/// A verified set kept under the backup-directory lock until the instance lock is revalidated.
pub(crate) struct StagedSet<'a> {
    filesystem: &'a dyn BackupFilesystem,
    deadline: Deadline,
    backups: PathBuf,
    guard: files::PartialGuard,
    _lock: fs::File,
    name: String,
    pre_migration: bool,
}

/// Builds or collects a set while its working path remains private.
fn stage_set<'a>(
    context: &BackupContext<'_>,
    facts: &BackupFacts<'_>,
    mode: SetMode<'_>,
    filesystem: &'a dyn BackupFilesystem,
) -> Result<StagedSet<'a>, BackupError> {
    let deadline = Deadline::after(context.timeout)?;
    let backups = files::prepare_backups_dir(context.data_dir)?
        .canonicalize()
        .map_err(io_error("resolve the backups directory"))?;
    let lock = files::acquire_lock(&backups)?;
    files::remove_stale_partials(&backups);
    let now = SystemTime::now();
    let stamp = names::compact_stamp(now);
    let pre_migration = matches!(context.kind, BackupKind::PreMigration { .. });
    let base = names::base_name(&context.kind, &stamp);
    let name = files::unique_name(&backups, &base, &stamp, pre_migration)?;
    let partial = files::create_partial(&backups, &name)?;
    let guard = files::PartialGuard::new(partial.clone());
    let set = partial.join("set");

    match mode {
        SetMode::Automatic => {
            let prepared = prepare(context)?;
            filesystem
                .create_dir(&set)
                .map_err(io_error("create the set directory"))?;
            let version = make_dump(&prepared, facts, &set, &deadline, filesystem)?;
            let source = tree::inventory(
                context.data_dir,
                facts.format.roots,
                Some((filesystem, &set)),
                &deadline,
            )?;
            check_key(context, &source)?;
            let copy = tree::inventory(&set, facts.format.roots, None, &deadline)?;
            if source != copy {
                return Err(BackupError::StatMismatch);
            }
            let entries = with_dump(copy, &set, &deadline)?;
            let manifest = Manifest::new(context, facts, names::iso_stamp(now), version, entries);
            let bytes = serde_json::to_vec_pretty(&manifest)
                .map_err(|_| BackupError::InvalidSet("the manifest could not be written"))?;
            let mut file = filesystem
                .create_file(&set.join(MANIFEST_FILE))
                .map_err(io_error("create the manifest"))?;
            filesystem
                .write(&mut file, &bytes)
                .map_err(io_error("write the manifest"))?;
            filesystem
                .sync_file(&file)
                .map_err(io_error("flush the manifest"))?;
            tree::check_top_level(&set, facts.format.roots)?;
            filesystem
                .sync_dir(&set)
                .map_err(io_error("flush the set directory"))?;
        }
        SetMode::Operator(arguments) => {
            run_operator(arguments, &set, &deadline)?;
            check_operator_set(context, facts, &set, &deadline)?;
            tree::sync_set(filesystem, &set, &deadline)?;
        }
    }
    filesystem
        .sync_dir(&partial)
        .map_err(io_error("flush the working directory"))?;
    filesystem
        .sync_dir(&backups)
        .map_err(io_error("flush the backups directory"))?;
    filesystem
        .sync_dir(context.data_dir)
        .map_err(io_error("flush DATA"))?;
    deadline.check()?;

    Ok(StagedSet {
        filesystem,
        deadline,
        backups,
        guard,
        _lock: lock,
        name,
        pre_migration,
    })
}

impl StagedSet<'_> {
    fn publish(self) -> Result<BackupSet, BackupError> {
        self.deadline.check()?;
        let partial = self.guard.path();
        let set = partial.join("set");
        let final_path = self.backups.join(&self.name);
        self.filesystem
            .rename(&set, &final_path)
            .map_err(io_error("publish the set"))?;
        if let Err(error) = self
            .filesystem
            .sync_dir(partial)
            .and_then(|()| self.filesystem.sync_dir(&self.backups))
        {
            // Withdraw a set whose publication could not be made durable.
            let _ = self.filesystem.rename(&final_path, &set);
            let _ = self.filesystem.sync_dir(&self.backups);
            return Err(io_error("flush the published set")(error));
        }

        let (removed, retention_incomplete) = if self.pre_migration {
            files::apply_retention(&self.backups, &self.name)
        } else {
            (Vec::new(), false)
        };
        Ok(BackupSet {
            name: self.name,
            path: final_path,
            removed,
            retention_incomplete,
        })
    }
}

fn check_key(context: &BackupContext<'_>, entries: &[tree::Entry]) -> Result<(), BackupError> {
    let digest = hex(&Sha256::digest(context.instance_key));
    if entries.iter().any(|entry| {
        entry.name == INSTANCE_KEY_FILE && entry.sha256.as_deref() == Some(digest.as_str())
    }) {
        Ok(())
    } else {
        Err(BackupError::InvalidSet(
            "the instance key differs from the validated key",
        ))
    }
}

fn make_dump(
    prepared: &Prepared,
    facts: &BackupFacts<'_>,
    set: &Path,
    deadline: &Deadline,
    filesystem: &dyn BackupFilesystem,
) -> Result<String, BackupError> {
    let mut probe = with_connection(process::tool_command(&prepared.pg_dump), prepared, false);
    probe.arg("--version");
    let version = process::run_capture(probe, &set.join(".version"), deadline)
        .map_err(tool_failure("pg_dump"))?;
    let version = process::version_line(&version);
    let tool_major = process::parse_major(&version).ok_or(BackupError::Tool {
        tool: "pg_dump",
        reason: ToolFailure::UnexpectedOutput,
    })?;
    let server_major = facts.server_version_num / 10_000;
    if tool_major < server_major {
        return Err(BackupError::ToolTooOld {
            tool_major,
            server_major,
        });
    }

    let dump_path = set.join(DUMP_FILE);
    // Create the archive with private permissions even while pg_dump is writing to it.
    drop(
        filesystem
            .create_file(&dump_path)
            .map_err(io_error("create the dump"))?,
    );
    let mut dump = with_connection(process::tool_command(&prepared.pg_dump), prepared, true);
    dump.arg("--format=custom").arg("--no-password");
    let mut file_argument = OsString::from("--file=");
    file_argument.push(&dump_path);
    dump.arg(file_argument);
    process::run(dump, deadline).map_err(tool_failure("pg_dump"))?;
    match fs::symlink_metadata(&dump_path) {
        Ok(meta) if meta.is_file() && meta.len() > 0 => {}
        Ok(_) => return Err(BackupError::EmptyDump),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(BackupError::EmptyDump);
        }
        Err(error) => return Err(io_error("inspect the dump")(error)),
    }
    filesystem
        .seal_file(&dump_path)
        .map_err(io_error("flush the dump"))?;

    let list = with_connection(process::tool_command(&prepared.pg_restore), prepared, false);
    check_archive(list, &dump_path, deadline)?;
    Ok(version)
}

fn check_archive(
    mut command: std::process::Command,
    dump: &Path,
    deadline: &Deadline,
) -> Result<(), BackupError> {
    command.args(["--list", "--format=custom"]).arg(dump);
    match process::run(command, deadline) {
        Ok(()) => Ok(()),
        Err(ToolFailure::Exit(_)) => Err(BackupError::InvalidDump),
        Err(reason) => Err(tool_failure("pg_restore")(reason)),
    }
}

fn with_dump(
    mut entries: Vec<tree::Entry>,
    set: &Path,
    deadline: &Deadline,
) -> Result<Vec<tree::Entry>, BackupError> {
    let dump = tree::regular(&set.join(DUMP_FILE), Path::new(DUMP_FILE), None, deadline)?;
    if dump.size == Some(0) {
        return Err(BackupError::EmptyDump);
    }
    entries.push(dump);
    entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

fn check_operator_set(
    context: &BackupContext<'_>,
    facts: &BackupFacts<'_>,
    set: &Path,
    deadline: &Deadline,
) -> Result<(), BackupError> {
    tree::check_top_level(set, facts.format.roots)?;
    let path = set.join(MANIFEST_FILE);
    tree::require_regular(&path)?;
    let manifest: Manifest = serde_json::from_reader(
        fs::File::open(&path).map_err(io_error("open the operator manifest"))?,
    )
    .map_err(|_| BackupError::InvalidSet("the operator manifest is invalid"))?;
    if !names::valid_iso_stamp(&manifest.created_utc) {
        return Err(BackupError::InvalidSet(
            "the manifest creation time must use yyyy-mm-ddThh:mm:ssZ",
        ));
    }
    let dump_major = process::pg_dump_major(&manifest.pg_dump_version).ok_or(
        BackupError::InvalidSet("the manifest dump version must be a pg_dump --version line"),
    )?;
    let source = tree::inventory(context.data_dir, facts.format.roots, None, deadline)?;
    check_key(context, &source)?;
    let copy = tree::inventory(set, facts.format.roots, None, deadline)?;
    if source != copy {
        return Err(BackupError::StatMismatch);
    }
    let entries = with_dump(copy, set, deadline)?;
    let expected = Manifest::new(
        context,
        facts,
        manifest.created_utc.clone(),
        manifest.pg_dump_version.clone(),
        entries,
    );
    let mut manifest = manifest;
    manifest.files.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    if manifest != expected || dump_major < facts.server_version_num / 10_000 {
        return Err(BackupError::InvalidSet(
            "the manifest does not match the instance and its backup files",
        ));
    }
    if !matches!(
        read_marker(set),
        Ok(Some(marker))
            if marker.instance_id.as_str() == facts.instance_id
                && marker.layout_version == facts.format.layout_version
    ) {
        return Err(BackupError::InvalidSet(
            "the saved DATA marker does not match the locked instance and layout",
        ));
    }
    let restore = match &context.tools {
        Some(tools) => tools.pg_restore.clone(),
        None => tool_path("pg_restore")?,
    };
    check_archive(
        process::tool_command(&restore),
        &set.join(DUMP_FILE),
        deadline,
    )
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct ManifestMigration {
    version: i64,
    checksum: String,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u32,
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    created_utc: String,
    postgres_server_version_num: u32,
    pg_dump_version: String,
    instance_id: String,
    layout_version: i32,
    journal_format: u32,
    predecessor_version: String,
    migrations: Vec<ManifestMigration>,
    files: Vec<tree::Entry>,
}

impl Manifest {
    fn new(
        context: &BackupContext<'_>,
        facts: &BackupFacts<'_>,
        created_utc: String,
        pg_dump_version: String,
        files: Vec<tree::Entry>,
    ) -> Self {
        let (kind, from, to) = match &context.kind {
            BackupKind::Manual => ("manual", None, None),
            BackupKind::PreMigration { from, to } => {
                ("pre-migration", Some(from.clone()), Some(to.clone()))
            }
        };
        Self {
            format: 2,
            kind: kind.to_owned(),
            from,
            to,
            created_utc,
            postgres_server_version_num: facts.server_version_num,
            pg_dump_version,
            instance_id: facts.instance_id.to_owned(),
            layout_version: facts.format.layout_version,
            journal_format: facts.format.journal_format,
            predecessor_version: facts.format.predecessor_version.to_owned(),
            migrations: facts
                .format
                .migrations
                .iter()
                .map(|stamp| ManifestMigration {
                    version: stamp.version,
                    checksum: stamp.checksum.to_owned(),
                })
                .collect(),
            files,
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{ErrorKind, Write};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::time::Instant;

    use crate::instance::{DataMarker, InstanceId, write_marker};
    use crate::start_guard::compatibility::DOMAIN_BASELINE;
    use crate::start_guard::{BackupReport, recover_existing};

    const PASSWORD: &str = "pwmarker";
    const KEY: [u8; 32] = [7; 32];
    const INSTANCE_ID: &str = "0b3c1e9a-0000-4000-8000-000000000001";
    const DUMP_OK: &str = "printf 'PGDMP-data' > \"$out\"";

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    /// A scratch directory with a data directory and a directory for fake tools.
    /// Serialises the tests that start child processes. A child forked by one test
    /// thread briefly shares the open files of the others (until it executes its
    /// program), which can make another test's backup lock look held.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct Env {
        root: PathBuf,
        data: PathBuf,
        record: PathBuf,
        url: DatabaseUrl,
        _serial: std::sync::MutexGuard<'static, ()>,
    }

    impl Env {
        fn new() -> Self {
            let serial = SERIAL
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let number = COUNTER.fetch_add(1, Ordering::SeqCst);
            let nanos = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos());
            let root = std::env::temp_dir().join(format!(
                "impluvium-backup-test-{}-{nanos:x}-{number}",
                std::process::id()
            ));
            let data = root.join("data");
            fs::create_dir_all(&data).unwrap();
            fs::write(data.join(INSTANCE_KEY_FILE), KEY).unwrap();
            write_marker(
                &data,
                &DataMarker {
                    instance_id: InstanceId::parse(INSTANCE_ID).unwrap(),
                    layout_version: DOMAIN_BASELINE.layout_version,
                },
            )
            .unwrap();
            fs::create_dir_all(root.join("tools")).unwrap();
            Self {
                record: root.join("record.txt"),
                url: DatabaseUrl::new(format!(
                    "postgres://backup%40user:{PASSWORD}@db.example.test:5433/appdb?sslmode=require"
                )),
                root,
                data,
                _serial: serial,
            }
        }

        fn backups(&self) -> PathBuf {
            self.data.join("backups")
        }

        /// Writes an executable script and returns its path.
        fn script(&self, body: &str) -> PathBuf {
            let number = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = self.root.join("tools").join(format!("tool-{number}"));
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o755)
                .open(&path)
                .unwrap();
            file.write_all(format!("#!/bin/sh\n{body}\n").as_bytes())
                .unwrap();
            file.sync_all().unwrap();
            path
        }

        /// A fake `pg_dump` that reports `version`, records its arguments and environment and then
        /// runs `action` with the target file in `$out`.
        fn tools(&self, version: &str, action: &str, restore_status: i32) -> ToolPaths {
            let dump = format!(
                "case \"$1\" in --version) env | sort > '{record}.version'; echo \"pg_dump (PostgreSQL) {version}\"; exit 0;; esac\n\
                 for a in \"$@\"; do case \"$a\" in --file=*) out=\"${{a#--file=}}\";; esac; done\n\
                 {{ for a in \"$@\"; do echo \"ARG:$a\"; done; env | sort; }} > '{record}'\n{action}",
                record = self.record.display()
            );
            ToolPaths {
                pg_dump: self.script(&dump),
                pg_restore: self.script(&format!(
                    "case \"$1\" in --list) exit {restore_status};; esac\nexit 2"
                )),
            }
        }

        fn context(&self, kind: BackupKind, tools: ToolPaths) -> BackupContext<'_> {
            BackupContext {
                database_url: &self.url,
                data_dir: &self.data,
                instance_key: &KEY,
                kind,
                mode: BackupMode::Auto,
                timeout: Duration::from_secs(20),
                tools: Some(tools),
            }
        }
    }

    impl Drop for Env {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn facts(version: u32) -> BackupFacts<'static> {
        BackupFacts {
            server_version_num: version,
            instance_id: INSTANCE_ID,
            format: &DOMAIN_BASELINE,
        }
    }

    fn make(
        context: &BackupContext<'_>,
        facts: &BackupFacts<'_>,
    ) -> Result<BackupSet, BackupError> {
        stage_set(context, facts, SetMode::Automatic, &LocalFilesystem)?.publish()
    }

    fn run_pre(
        port: &dyn BackupPort,
        context: &BackupContext<'_>,
        facts: &BackupFacts<'_>,
    ) -> Result<BackupOutcome, BackupError> {
        port.stage(context, facts)?.publish()
    }

    fn entries(directory: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != files::LOCK_FILE)
            .collect();
        names.sort();
        names
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn pre(from: &str, to: &str) -> BackupKind {
        BackupKind::PreMigration {
            from: from.to_owned(),
            to: to.to_owned(),
        }
    }

    #[test]
    fn a_manual_set_is_complete_private_and_free_of_secrets_in_arguments() {
        let env = Env::new();
        fs::write(env.data.join(DATA_MARKER_FILE), b"marker-bytes\n").unwrap();
        let tools = env.tools("18.7", DUMP_OK, 0);
        let context = env.context(BackupKind::Manual, tools);
        // pg_dump 18 against a server 16 is fine.
        let set = make(&context, &facts(160_004)).unwrap();
        assert!(set.name.starts_with("manual-") && set.name.ends_with('Z'));
        assert!(set.removed.is_empty() && !set.retention_incomplete);
        assert_eq!(set.path, env.backups().join(&set.name));
        assert_eq!(entries(&env.backups()), [set.name.as_str()]);
        assert_eq!(
            entries(&set.path),
            [
                ".impluvium-instance",
                "database.dump",
                "instance.key",
                "manifest.json"
            ]
        );
        assert_eq!(mode(&env.backups()), 0o700);
        assert_eq!(mode(&set.path), 0o700);
        for file in entries(&set.path) {
            assert_eq!(mode(&set.path.join(&file)), 0o600, "{file}");
        }
        assert_eq!(fs::read(set.path.join("instance.key")).unwrap(), KEY);
        assert_eq!(
            fs::read(set.path.join(".impluvium-instance")).unwrap(),
            b"marker-bytes\n"
        );
        assert_eq!(
            fs::read(set.path.join("database.dump")).unwrap(),
            b"PGDMP-data"
        );

        let manifest = fs::read_to_string(set.path.join(MANIFEST_FILE)).unwrap();
        assert!(!manifest.contains(PASSWORD));
        let manifest: Manifest = serde_json::from_str(&manifest).unwrap();
        assert_eq!(manifest.format, 2);
        assert_eq!(manifest.kind, "manual");
        assert_eq!(manifest.instance_id, INSTANCE_ID);
        assert_eq!(manifest.layout_version, DOMAIN_BASELINE.layout_version);
        assert_eq!(manifest.journal_format, DOMAIN_BASELINE.journal_format);
        assert_eq!(manifest.postgres_server_version_num, 160_004);
        assert_eq!(manifest.pg_dump_version, "pg_dump (PostgreSQL) 18.7");
        assert_eq!(
            manifest
                .files
                .iter()
                .map(|file| (file.name.as_str(), file.size))
                .collect::<Vec<_>>(),
            [
                (DATA_MARKER_FILE, Some(13)),
                (DUMP_FILE, Some(10)),
                (INSTANCE_KEY_FILE, Some(32))
            ]
        );

        // The version probe sees the connection settings, but not the password.
        let probe = fs::read_to_string(format!("{}.version", env.record.display())).unwrap();
        assert!(probe.contains("PGHOST=db.example.test") && probe.contains("PGPORT=5433"));
        assert!(!probe.contains("PGPASSWORD") && !probe.contains(PASSWORD));

        let record = fs::read_to_string(&env.record).unwrap();
        let (arguments, environment): (Vec<&str>, Vec<&str>) =
            record.lines().partition(|line| line.starts_with("ARG:"));
        assert!(arguments.contains(&"ARG:--format=custom"));
        assert!(arguments.contains(&"ARG:--no-password"));
        assert!(arguments.iter().any(|line| line.starts_with("ARG:--file=")));
        let argument_text = arguments.join("\n");
        for secret in [
            PASSWORD,
            "backup@user",
            "backup%40user",
            "db.example",
            "appdb",
        ] {
            assert!(!argument_text.contains(secret), "{secret} in the arguments");
        }
        for expected in [
            "PGPASSWORD=pwmarker",
            "PGUSER=backup@user",
            "PGHOST=db.example.test",
            "PGPORT=5433",
            "PGDATABASE=appdb",
            "PGSSLMODE=require",
            "LANG=C",
        ] {
            assert!(environment.contains(&expected), "{expected}");
        }
        let allowed = [
            "PGPASSWORD",
            "PGUSER",
            "PGHOST",
            "PGPORT",
            "PGDATABASE",
            "PGSSLMODE",
            "LANG",
            "PATH",
            "PWD",
            "OLDPWD",
            "SHLVL",
            "_",
        ];
        for line in &environment {
            let name = line.split('=').next().unwrap();
            assert!(allowed.contains(&name), "unexpected variable {name}");
        }
    }

    #[test]
    fn a_missing_marker_prevents_completion() {
        let env = Env::new();
        fs::remove_file(env.data.join(DATA_MARKER_FILE)).unwrap();
        let tools = env.tools("18.7", DUMP_OK, 0);
        let context = env.context(pre("0001", "0002"), tools);
        let error = make(&context, &facts(180_007)).unwrap_err();
        assert!(matches!(
            error,
            BackupError::Io {
                kind: ErrorKind::NotFound,
                ..
            }
        ));
        assert!(entries(&env.backups()).is_empty());
    }

    #[test]
    fn failures_leave_no_set_no_partial_and_earlier_sets_intact() {
        let env = Env::new();
        let good = env.tools("18.7", DUMP_OK, 0);
        let first = make(&env.context(BackupKind::Manual, good), &facts(180_007)).unwrap();
        let before = entries(&first.path);
        let cases: Vec<(&str, ToolPaths, &str)> = vec![
            (
                "dump exits 1",
                env.tools("18.7", "exit 1", 0),
                "exited with status 1",
            ),
            ("empty dump", env.tools("18.7", ": > \"$out\"", 0), "empty"),
            ("no file", env.tools("18.7", "exit 0", 0), "empty"),
            (
                "dump not readable",
                env.tools("18.7", DUMP_OK, 1),
                "pg_restore --list",
            ),
            (
                "garbled version",
                env.tools("x", DUMP_OK, 0),
                "not understood",
            ),
        ];
        for (label, tools, expected) in cases {
            let error =
                make(&env.context(BackupKind::Manual, tools), &facts(180_007)).expect_err(label);
            let text = error.to_string();
            assert!(text.contains(expected), "{label}: {text}");
            assert!(
                !text.contains(PASSWORD) && !text.contains("db.example"),
                "{label}"
            );
            assert_eq!(entries(&env.backups()), [first.name.as_str()], "{label}");
            assert_eq!(entries(&first.path), before, "{label}");
        }
    }

    #[test]
    fn a_missing_tool_fails() {
        let env = Env::new();
        let working = env.tools("18.7", DUMP_OK, 0);
        let missing = Path::new("/nonexistent-impluvium-dir/tool").to_path_buf();
        let no_dump = ToolPaths {
            pg_dump: missing.clone(),
            pg_restore: working.pg_restore.clone(),
        };
        let error = make(&env.context(BackupKind::Manual, no_dump), &facts(180_007)).unwrap_err();
        assert!(matches!(
            error,
            BackupError::Tool {
                tool: "pg_dump",
                reason: ToolFailure::Missing
            }
        ));
        let no_restore = ToolPaths {
            pg_dump: working.pg_dump,
            pg_restore: missing,
        };
        let error = make(
            &env.context(BackupKind::Manual, no_restore),
            &facts(180_007),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            BackupError::Tool {
                tool: "pg_restore",
                reason: ToolFailure::Missing
            }
        ));
        assert!(entries(&env.backups()).is_empty());
    }

    #[test]
    fn a_tool_older_than_the_server_fails() {
        let env = Env::new();
        let tools = env.tools("16.3", DUMP_OK, 0);
        let error = make(&env.context(BackupKind::Manual, tools), &facts(180_007)).unwrap_err();
        assert!(matches!(
            error,
            BackupError::ToolTooOld {
                tool_major: 16,
                server_major: 18
            }
        ));
        assert!(entries(&env.backups()).is_empty());
    }

    #[test]
    fn a_slow_tool_is_killed_at_the_time_limit() {
        let env = Env::new();
        let tools = env.tools("18.7", "exec sleep 30", 0);
        let mut context = env.context(BackupKind::Manual, tools);
        context.timeout = Duration::from_secs(2);
        let started = Instant::now();
        let error = make(&context, &facts(180_007)).unwrap_err();
        assert!(matches!(
            error,
            BackupError::Tool {
                tool: "pg_dump",
                reason: ToolFailure::Timeout
            }
        ));
        assert!(started.elapsed() < Duration::from_secs(20));
        assert!(entries(&env.backups()).is_empty());
    }

    #[test]
    fn io_failures_clean_up_and_keep_earlier_sets() {
        let env = Env::new();
        fs::write(env.data.join(DATA_MARKER_FILE), b"m").unwrap();
        let good = env.tools("18.7", DUMP_OK, 0);
        let first = make(&env.context(BackupKind::Manual, good), &facts(180_007)).unwrap();
        let before = entries(&first.path);
        // File creation runs for the dump, key, marker, and manifest in order.
        for kind in [ErrorKind::StorageFull, ErrorKind::PermissionDenied] {
            for number in 1..=4 {
                let tools = env.tools("18.7", DUMP_OK, 0);
                files::test_hook::fail_write(number, kind);
                let result = make(&env.context(BackupKind::Manual, tools), &facts(180_007));
                files::test_hook::clear();
                match result {
                    Err(BackupError::Io { kind: found, step }) => {
                        assert_eq!(found, kind, "write {number}");
                        assert!(!step.contains('/'));
                    }
                    other => panic!("write {number}: expected an I/O error, got {other:?}"),
                }
                assert_eq!(
                    entries(&env.backups()),
                    [first.name.as_str()],
                    "write {number}"
                );
                assert_eq!(entries(&first.path), before);
            }
        }
    }

    #[test]
    fn retention_keeps_three_pre_migration_sets_and_every_manual_one() {
        let env = Env::new();
        let mut manual = Vec::new();
        for _ in 0..2 {
            let tools = env.tools("18.7", DUMP_OK, 0);
            manual.push(
                make(&env.context(BackupKind::Manual, tools), &facts(180_007))
                    .unwrap()
                    .name,
            );
        }
        let mut created: Vec<String> = Vec::new();
        for number in 0..5 {
            let tools = env.tools("18.7", DUMP_OK, 0);
            let kind = pre(&format!("{number:04}"), &format!("{:04}", number + 1));
            let set = make(&env.context(kind, tools), &facts(180_007)).unwrap();
            let expected_removed: Vec<String> = if number >= 3 {
                vec![created[number - 3].clone()]
            } else {
                Vec::new()
            };
            assert_eq!(set.removed, expected_removed, "run {number}");
            assert!(!set.retention_incomplete);
            created.push(set.name);
        }
        let mut expected: Vec<String> = created[2..].to_vec();
        expected.extend(manual);
        expected.sort();
        assert_eq!(entries(&env.backups()), expected);
    }

    #[test]
    fn stale_partials_are_removed_and_incomplete_sets_never_count() {
        let env = Env::new();
        let backups = env.backups();
        fs::create_dir_all(backups.join(".partial-old-1")).unwrap();
        fs::write(backups.join(".partial-old-1").join("database.dump"), b"x").unwrap();
        fs::create_dir_all(backups.join("pre-a-b-20200101T000000Z")).unwrap();
        for number in 0..4 {
            let tools = env.tools("18.7", DUMP_OK, 0);
            let kind = pre("a", &number.to_string());
            make(&env.context(kind, tools), &facts(180_007)).unwrap();
        }
        let found = entries(&backups);
        assert!(
            found.iter().all(|name| !name.starts_with(".partial-")),
            "{found:?}"
        );
        // The directory without a manifest is neither counted nor removed.
        assert!(found.contains(&"pre-a-b-20200101T000000Z".to_owned()));
        assert_eq!(found.len(), 4);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_zero_exit_without_a_complete_set_stops_before_recovery() {
        let env = Env::new();
        let program = env.script(&format!(
            "printf '%s|%s|%s' \"$1\" \"$2\" \"$3\" > '{}'\nmkdir \"$3\"",
            env.record.display()
        ));
        let literal = "$(touch impluvium-injection-x); `touch impluvium-injection-y`; a b";
        let tools = env.tools("18.7", DUMP_OK, 0);
        let mut context = env.context(pre("1", "2"), tools);
        context.mode = BackupMode::Command(vec![
            program.display().to_string(),
            literal.to_owned(),
            "second".to_owned(),
        ]);
        let facts = facts(180_007);
        let error = recover_existing(
            facts.format,
            Some((&context, &facts)),
            BACKUP,
            &|_| unreachable!("an incomplete set is not reported as complete"),
            async || unreachable!("an incomplete set cannot be published"),
            async |_| unreachable!("recovery must not start"),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            error,
            StartError::Backup(BackupError::InvalidSet(_))
        ));
        let record = fs::read_to_string(&env.record).unwrap();
        let prefix = format!("{literal}|second|");
        let target = Path::new(record.strip_prefix(&prefix).unwrap());
        assert!(target.starts_with(env.backups().canonicalize().unwrap()));
        assert!(!target.exists());
        assert!(!Path::new("impluvium-injection-x").exists());
        assert!(!Path::new("impluvium-injection-y").exists());
        assert!(entries(&env.backups()).is_empty());
    }

    #[test]
    fn command_mode_reports_every_kind_of_failure() {
        let env = Env::new();
        let tools = env.tools("18.7", DUMP_OK, 0);
        let mut context = env.context(pre("1", "2"), tools);
        context.timeout = Duration::from_secs(1);
        let cases = [
            (env.script("exit 3"), ToolFailure::Exit(3)),
            (env.script("kill -9 $$"), ToolFailure::Signal),
            (env.script("exec sleep 30"), ToolFailure::Timeout),
            (
                PathBuf::from("/nonexistent-impluvium-dir/backup"),
                ToolFailure::Missing,
            ),
        ];
        for (program, expected) in cases {
            context.mode = BackupMode::Command(vec![program.display().to_string()]);
            match run_pre(BACKUP, &context, &facts(180_007)) {
                Err(BackupError::Operator(found)) => assert_eq!(found, expected),
                other => panic!("expected {expected:?}, got {other:?}"),
            }
        }
        assert!(entries(&env.backups()).is_empty());
    }

    fn operator_set<'a>(env: &'a Env, facts: &BackupFacts<'_>) -> (BackupContext<'a>, BackupSet) {
        let tools = env.tools("18.7", DUMP_OK, 0);
        let mut context = env.context(pre("1", "2"), tools);
        let supplied = make(&context, facts).unwrap();
        let program = env.script("set -e\ncp -a -- \"$1\" \"$2.work\"\nmv -- \"$2.work\" \"$2\"");
        context.mode = BackupMode::Command(vec![
            program.display().to_string(),
            supplied.path.display().to_string(),
        ]);
        (context, supplied)
    }

    #[test]
    fn command_sets_must_match_the_old_instance_and_file_stats() {
        let env = Env::new();
        let facts = facts(180_007);
        let (context, supplied) = operator_set(&env, &facts);
        let BackupOutcome::Operator(set) = run_pre(BACKUP, &context, &facts).unwrap() else {
            panic!("expected a verified operator set");
        };
        assert_ne!(set.path, supplied.path);
        assert!(set.path.join(MANIFEST_FILE).is_file());

        let manifest_path = supplied.path.join(MANIFEST_FILE);
        let original = fs::read_to_string(&manifest_path).unwrap();
        for (bound, mismatched) in [
            (INSTANCE_ID, "another-instance"),
            (facts.format.migrations[0].checksum, "00"),
        ] {
            fs::write(&manifest_path, original.replace(bound, mismatched)).unwrap();
            assert!(matches!(
                run_pre(BACKUP, &context, &facts),
                Err(BackupError::InvalidSet(_))
            ));
        }
        fs::write(&manifest_path, original).unwrap();

        fs::File::open(env.data.join(DATA_MARKER_FILE))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1))
            .unwrap();
        assert!(matches!(
            run_pre(BACKUP, &context, &facts),
            Err(BackupError::StatMismatch)
        ));
        assert_eq!(entries(&env.backups()).len(), 2);
    }

    #[test]
    fn command_requires_the_saved_marker_to_match_the_locked_instance_and_layout() {
        let env = Env::new();
        let facts = facts(180_007);
        let (mut context, supplied) = operator_set(&env, &facts);
        let program = env.script(
            "set -e\ncp -p -- \"$1/.impluvium-instance\" \"$2/.impluvium-instance\"\n\
             cp -a -- \"$1\" \"$3.work\"\nmv -- \"$3.work\" \"$3\"",
        );
        context.mode = BackupMode::Command(vec![
            program.display().to_string(),
            supplied.path.display().to_string(),
            env.data.display().to_string(),
        ]);
        let original = read_marker(&env.data).unwrap().unwrap();
        let source_path = env.data.join(DATA_MARKER_FILE);
        let marker_path = supplied.path.join(DATA_MARKER_FILE);
        let manifest_path = supplied.path.join(MANIFEST_FILE);
        let mut manifest: Manifest =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        let before = entries(&env.backups());

        for marker in [
            DataMarker {
                instance_id: InstanceId::parse("0b3c1e9a-0000-4000-8000-000000000002").unwrap(),
                ..original.clone()
            },
            DataMarker {
                layout_version: original.layout_version + 1,
                ..original.clone()
            },
        ] {
            fs::write(&source_path, original.to_text()).unwrap();
            fs::write(&marker_path, marker.to_text()).unwrap();
            let entry = manifest
                .files
                .iter_mut()
                .find(|entry| entry.name == DATA_MARKER_FILE)
                .unwrap();
            *entry = tree::regular(
                &marker_path,
                Path::new(DATA_MARKER_FILE),
                None,
                &Deadline::after(context.timeout).unwrap(),
            )
            .unwrap();
            fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

            assert!(matches!(
                run_pre(BACKUP, &context, &facts),
                Err(BackupError::InvalidSet(
                    "the saved DATA marker does not match the locked instance and layout"
                ))
            ));
            assert_eq!(read_marker(&env.data).unwrap(), Some(marker));
            assert_eq!(entries(&env.backups()), before);
        }
    }

    #[test]
    fn command_refuses_a_malformed_manifest_creation_time() {
        let env = Env::new();
        let facts = facts(180_007);
        let (context, supplied) = operator_set(&env, &facts);
        let path = supplied.path.join(MANIFEST_FILE);
        let mut manifest: Manifest = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for time in [
            "2026-02-29T12:00:00Z",
            "2024-04-31T12:00:00Z",
            "2024-02-29T24:00:00Z",
            "2024-02-29T12:00:00+00:00",
            "2024-02-29T12:00:00",
        ] {
            manifest.created_utc = time.to_owned();
            fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
            assert!(
                matches!(
                    run_pre(BACKUP, &context, &facts),
                    Err(BackupError::InvalidSet(
                        "the manifest creation time must use yyyy-mm-ddThh:mm:ssZ"
                    ))
                ),
                "{time}"
            );
        }
        assert_eq!(entries(&env.backups()), [supplied.name.as_str()]);

        manifest.created_utc = "2024-02-29T23:59:59Z".to_owned();
        fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(matches!(
            run_pre(BACKUP, &context, &facts),
            Ok(BackupOutcome::Operator(_))
        ));
    }

    #[test]
    fn command_refuses_a_malformed_manifest_dump_version() {
        let env = Env::new();
        let facts = facts(180_007);
        let (context, supplied) = operator_set(&env, &facts);
        let path = supplied.path.join(MANIFEST_FILE);
        let mut manifest: Manifest = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for version in [
            "18.7",
            "pg_restore (PostgreSQL) 18.7",
            "pg_dump (PostgreSQL) 18",
            "pg_dump (PostgreSQL) 18.bad",
            "pg_dump (PostgreSQL) 18.7 (Debian) extra",
            "pg_dump (PostgreSQL) 18.7\nsecond line",
        ] {
            manifest.pg_dump_version = version.to_owned();
            fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
            assert!(
                matches!(
                    run_pre(BACKUP, &context, &facts),
                    Err(BackupError::InvalidSet(
                        "the manifest dump version must be a pg_dump --version line"
                    ))
                ),
                "{version}"
            );
        }
        assert_eq!(entries(&env.backups()), [supplied.name.as_str()]);

        manifest.pg_dump_version = "pg_dump (PostgreSQL) 18.7 (Debian 18.7-1.pgdg13+1)".to_owned();
        fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(matches!(
            run_pre(BACKUP, &context, &facts),
            Ok(BackupOutcome::Operator(_))
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn mode_off_reports_the_skip_before_running_recovery() {
        let env = Env::new();
        let tools = env.tools("18.7", DUMP_OK, 0);
        let mut context = env.context(pre("1", "2"), tools);
        context.mode = BackupMode::Off;
        let facts = facts(180_007);
        let events = std::sync::Mutex::new(Vec::new());
        let report = recover_existing(
            facts.format,
            Some((&context, &facts)),
            BACKUP,
            &|report| {
                assert_eq!(*report, BackupReport::Skipped);
                events.lock().unwrap().push("backup skipped");
            },
            async || Ok(()),
            async |_| {
                events.lock().unwrap().push("recovered");
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(report, BackupReport::Skipped);
        assert_eq!(*events.lock().unwrap(), ["backup skipped", "recovered"]);
        assert!(!env.backups().exists());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn missing_recovery_registration_stops_even_with_backups_off() {
        let env = Env::new();
        let tools = env.tools("18.7", DUMP_OK, 0);
        let mut context = env.context(pre("1", "2"), tools);
        context.mode = BackupMode::Off;
        let format = Format {
            recovery: None,
            ..DOMAIN_BASELINE
        };
        let facts = BackupFacts {
            format: &format,
            ..facts(180_007)
        };
        let error = recover_existing(
            &format,
            Some((&context, &facts)),
            BACKUP,
            &|_| unreachable!("the adapter must be selected first"),
            async || unreachable!("the adapter must be selected first"),
            async |_| unreachable!("recovery must not start"),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, StartError::MissingRecoveryAdapter));
        assert!(!env.backups().exists());
    }

    fn synthetic_tree(env: &Env) -> (Format, SystemTime) {
        let data = env.data.join("managed");
        fs::create_dir_all(data.join("pending")).unwrap();
        let path = data.join("content");
        fs::write(&path, b"example content").unwrap();
        let modified = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789);
        fs::File::open(path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        std::os::unix::fs::symlink("../content", data.join("pending/reference")).unwrap();
        (
            Format {
                roots: &["managed"],
                ..DOMAIN_BASELINE
            },
            modified,
        )
    }

    #[test]
    fn the_registered_tree_is_copied_with_exact_stats_and_confined_links() {
        let env = Env::new();
        let (format, modified) = synthetic_tree(&env);
        fs::create_dir(env.data.join("library")).unwrap();
        fs::write(env.data.join("library/external"), b"external").unwrap();
        let tools = env.tools("18.7", DUMP_OK, 0);
        let facts = BackupFacts {
            format: &format,
            ..facts(180_007)
        };
        let context = env.context(BackupKind::Manual, tools);
        let set = make(&context, &facts).unwrap();
        let path = set.path.join("managed/content");
        assert_eq!(fs::read(&path).unwrap(), b"example content");
        let stat = fs::metadata(path).unwrap();
        assert_eq!(stat.len(), 15);
        assert_eq!(stat.modified().unwrap(), modified);
        assert_eq!(
            fs::read_link(set.path.join("managed/pending/reference")).unwrap(),
            Path::new("../content")
        );
        assert!(!set.path.join("library").exists());
        assert!(!set.path.join("backups").exists());
        let manifest = fs::read_to_string(set.path.join(MANIFEST_FILE)).unwrap();
        assert!(manifest.contains("\"mtime_ns\": 1700000000123456789"));
        let manifest: Manifest = serde_json::from_str(&manifest).unwrap();
        let content = manifest
            .files
            .iter()
            .find(|file| file.name == "managed/content")
            .unwrap();
        assert_eq!(
            content.sha256.as_deref(),
            Some("a2dee47ba6268925da97750ab742baf67f02e2fb54ce23d499fb66a5b0222903")
        );

        std::os::unix::fs::symlink("../../library", env.data.join("managed/pending/external"))
            .unwrap();
        assert!(matches!(
            make(&context, &facts),
            Err(BackupError::InvalidSet(_))
        ));
        assert_eq!(entries(&env.backups()), [set.name.as_str()]);
    }

    struct FaultyTimes {
        modified: SystemTime,
        round: bool,
        attempted: AtomicBool,
    }

    impl BackupFilesystem for FaultyTimes {
        fn set_modified(&self, file: &fs::File, modified: SystemTime) -> std::io::Result<()> {
            if modified != self.modified {
                return file.set_modified(modified);
            }
            self.attempted.store(true, Ordering::Relaxed);
            if self.round {
                file.set_modified(modified - Duration::from_nanos(123_456_789))
            } else {
                Err(ErrorKind::Unsupported.into())
            }
        }

        fn rename(&self, _: &Path, _: &Path) -> std::io::Result<()> {
            panic!("a failed file copy must not be published")
        }
    }

    async fn backup_stops_at_a_copy_stat_error(round: bool) -> StartError {
        let env = Env::new();
        let (format, modified) = synthetic_tree(&env);
        let tools = env.tools("18.7", DUMP_OK, 0);
        let context = env.context(pre("1", "2"), tools);
        let facts = BackupFacts {
            format: &format,
            ..facts(180_007)
        };
        let previous = make(&context, &facts).unwrap();
        let filesystem = FaultyTimes {
            modified,
            round,
            attempted: AtomicBool::new(false),
        };
        let error = recover_existing(
            &format,
            Some((&context, &facts)),
            &LocalBackup(&filesystem),
            &|_| unreachable!("the backup must not report completion"),
            async || unreachable!("an unverified copy cannot be published"),
            async |_| unreachable!("recovery must not run after backup failure"),
        )
        .await
        .expect_err("the migration step may only follow a successful backup and recovery");
        assert!(filesystem.attempted.load(Ordering::Relaxed));
        assert_eq!(entries(&env.backups()), [previous.name.as_str()]);
        assert!(previous.path.join(MANIFEST_FILE).is_file());
        error
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_time_setting_error_aborts_the_set_before_recovery() {
        assert!(matches!(
            backup_stops_at_a_copy_stat_error(false).await,
            StartError::Backup(BackupError::Io {
                step: "set the copy modification time",
                kind: ErrorKind::Unsupported,
            })
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_rounded_copy_time_aborts_the_set_before_recovery() {
        assert!(matches!(
            backup_stops_at_a_copy_stat_error(true).await,
            StartError::Backup(BackupError::StatMismatch)
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn ownership_is_revalidated_before_publication_reporting_and_retention() {
        let env = Env::new();
        let tools = env.tools("18.7", DUMP_OK, 0);
        let context = env.context(pre("1", "2"), tools);
        let facts = facts(180_007);
        let backups = env.backups();
        let old_sets: Vec<_> = (1..=3)
            .map(|day| format!("pre-a-b-2099010{day}T000000Z"))
            .collect();
        for name in &old_sets {
            fs::create_dir_all(backups.join(name)).unwrap();
            fs::write(backups.join(name).join(MANIFEST_FILE), b"{}").unwrap();
        }
        let assert_staged = || {
            let names = entries(&backups);
            let mut staged = names
                .iter()
                .filter(|name| name.starts_with(files::PARTIAL_PREFIX));
            let partial = staged.next().expect("a set is still staged");
            assert!(
                backups
                    .join(partial)
                    .join("set")
                    .join(MANIFEST_FILE)
                    .is_file()
            );
            assert!(staged.next().is_none());
            assert_eq!(names.into_iter().skip(1).collect::<Vec<_>>(), old_sets);
        };

        let error = recover_existing(
            facts.format,
            Some((&context, &facts)),
            BACKUP,
            &|_| unreachable!("the guard lost ownership before completing the backup"),
            async || {
                assert_staged();
                Err(StartError::OwnershipLost)
            },
            async |_| unreachable!("recovery requires ownership"),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, StartError::OwnershipLost));
        assert_eq!(entries(&backups), old_sets);

        let reported = AtomicBool::new(false);
        let report = recover_existing(
            facts.format,
            Some((&context, &facts)),
            BACKUP,
            &|report| {
                let BackupReport::Created { name } = report else {
                    panic!("expected a completed set");
                };
                assert!(backups.join(name).join(MANIFEST_FILE).is_file());
                assert!(!backups.join(&old_sets[0]).exists(), "retention has run");
                reported.store(true, Ordering::Relaxed);
            },
            async || {
                assert_staged();
                assert!(!reported.load(Ordering::Relaxed));
                Ok(())
            },
            async |_| {
                assert!(reported.load(Ordering::Relaxed));
                Ok(())
            },
        )
        .await
        .unwrap();
        assert!(matches!(report, BackupReport::Created { .. }));
        assert_eq!(entries(&backups).len(), 3);
    }

    #[test]
    fn a_failed_publication_sync_withdraws_the_new_set() {
        struct FailPublication(AtomicBool);

        impl BackupFilesystem for FailPublication {
            fn sync_dir(&self, path: &Path) -> std::io::Result<()> {
                if path.ends_with(files::BACKUPS_DIR) && self.0.swap(false, Ordering::Relaxed) {
                    return Err(ErrorKind::StorageFull.into());
                }
                files::sync_dir(path)
            }

            fn rename(&self, source: &Path, target: &Path) -> std::io::Result<()> {
                fs::rename(source, target)?;
                self.0.store(
                    target
                        .parent()
                        .is_some_and(|path| path.ends_with(files::BACKUPS_DIR)),
                    Ordering::Relaxed,
                );
                Ok(())
            }
        }

        let env = Env::new();
        let tools = env.tools("18.7", DUMP_OK, 0);
        let context = env.context(pre("1", "2"), tools);
        let facts = facts(180_007);
        let previous = make(&context, &facts).unwrap();
        let filesystem = FailPublication(AtomicBool::new(false));
        assert!(matches!(
            run_pre(&LocalBackup(&filesystem), &context, &facts),
            Err(BackupError::Io {
                step: "flush the published set",
                kind: ErrorKind::StorageFull,
            })
        ));
        assert_eq!(entries(&env.backups()), [previous.name.as_str()]);
        assert!(previous.path.join(MANIFEST_FILE).is_file());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn unusable_contexts_are_rejected() {
        let env = Env::new();
        let tools = env.tools("18.7", DUMP_OK, 0);
        let mut context = env.context(pre("1", "2"), tools.clone());
        let facts = facts(180_007);
        context.timeout = Duration::ZERO;
        assert!(matches!(
            run_pre(BACKUP, &context, &facts),
            Err(BackupError::InvalidInput(_))
        ));
        context.timeout = Duration::from_secs(5);
        context.mode = BackupMode::Command(Vec::new());
        assert!(matches!(
            run_pre(BACKUP, &context, &facts),
            Err(BackupError::InvalidInput(_))
        ));
        let mut manual = env.context(BackupKind::Manual, tools.clone());
        assert!(matches!(
            run_pre(BACKUP, &manual, &facts),
            Err(BackupError::InvalidInput(_))
        ));
        manual.timeout = Duration::MAX;
        let keys = PublicKeys {
            content_public_key: [0; 32],
            content_key_id: [0; 8],
            ticket_key_id: [0; 8],
        };
        assert!(matches!(
            backup_manual(&manual, &keys).await,
            Err(StartError::Backup(BackupError::InvalidInput(_)))
        ));
        assert!(!env.backups().exists());
        let missing = PathBuf::from("/nonexistent-impluvium-dir/data");
        let mut context = env.context(BackupKind::Manual, tools);
        context.data_dir = &missing;
        assert!(matches!(
            make(&context, &facts),
            Err(BackupError::Io { .. })
        ));
    }

    #[test]
    fn retention_never_removes_the_new_set_even_when_the_clock_is_behind() {
        let env = Env::new();
        let backups = env.backups();
        for day in 1..=3 {
            let old = backups.join(format!("pre-a-b-2099010{day}T000000Z"));
            fs::create_dir_all(&old).unwrap();
            fs::write(old.join("manifest.json"), b"{}").unwrap();
        }
        let tools = env.tools("18.7", DUMP_OK, 0);
        let set = make(&env.context(pre("c", "d"), tools), &facts(180_007)).unwrap();
        assert_eq!(set.removed, ["pre-a-b-20990101T000000Z"]);
        assert!(!set.removed.contains(&set.name));
        let mut expected = vec![
            "pre-a-b-20990102T000000Z".to_owned(),
            "pre-a-b-20990103T000000Z".to_owned(),
            set.name.clone(),
        ];
        expected.sort();
        assert_eq!(entries(&backups), expected);
    }

    #[test]
    fn connection_settings_from_the_environment_are_refused() {
        let only =
            |set: &'static str| move |name: &str| (name == set).then(|| OsString::from("value"));
        let cases = [
            ("postgres://u:p@:5432/d", "PGHOST"),
            ("postgres://u:p@:5432/d", "PGHOSTADDR"),
            ("postgres://u:p@h/d", "PGPORT"),
            ("postgres://h:5432/d", "PGUSER"),
            ("postgres://u:p@h:5432", "PGDATABASE"),
        ];
        for (url, variable) in cases {
            let environment = url::libpq_environment(url).unwrap();
            let lookup = only(variable);
            assert!(
                matches!(
                    refuse_ambient(&environment, &lookup),
                    Err(BackupError::Url(_))
                ),
                "{variable}"
            );
            // Nothing set: accepted.
            assert!(
                refuse_ambient(&environment, &|_| None).is_ok(),
                "{variable}"
            );
        }
        // A URL with every part is accepted whatever the environment holds.
        let environment = url::libpq_environment("postgres://u:p@h:5432/d").unwrap();
        let everything = |_: &str| Some(OsString::from("value"));
        assert!(refuse_ambient(&environment, &everything).is_ok());
    }

    #[test]
    fn a_second_backup_is_refused_while_the_lock_is_held() {
        let env = Env::new();
        let tools = env.tools("18.7", DUMP_OK, 0);
        let first = make(&env.context(BackupKind::Manual, tools), &facts(180_007)).unwrap();
        let backups = env.backups();
        fs::create_dir_all(backups.join(".partial-old-1")).unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(backups.join(".lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let before = entries(&backups);
        let tools = env.tools("18.7", DUMP_OK, 0);
        let error = make(&env.context(BackupKind::Manual, tools), &facts(180_007)).unwrap_err();
        assert!(matches!(error, BackupError::AlreadyRunning), "{error}");
        assert_eq!(entries(&backups), before);
        assert!(backups.join(".lock").exists());
        drop(lock);
        let tools = env.tools("18.7", DUMP_OK, 0);
        make(&env.context(BackupKind::Manual, tools), &facts(180_007)).unwrap();
        let found = entries(&backups);
        assert!(found.contains(&first.name) && found.len() == 2, "{found:?}");
    }

    #[test]
    fn the_mode_debug_output_hides_operator_arguments() {
        let mode = BackupMode::Command(vec!["/bin/backup".to_owned(), "secret-arg".to_owned()]);
        assert_eq!(format!("{mode:?}"), "Command(<2 arguments>)");
        assert_eq!(format!("{:?}", BackupMode::Off), "Off");
    }
}
