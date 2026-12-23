// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Database adapters implementing the application ports.
//!
//! This crate owns the one PostgreSQL connection pool of the server and the
//! embedded schema migrations. It is the only product crate that reaches sqlx; the development tool `server-xtask` uses it too.
//!
//! The [`backup`] module makes the database backups that precede migrations and the
//! standalone backup command.
//!
//! The [`start_guard`] module is the database part of the server start: one owner per database,
//! the identity of database, data directory and instance key, and the migration.
//!
//! The library records are read and changed through the ports in [`domain::ports::library`],
//! which [`Database`] implements. [`FileObjectStore`] keeps the files of stored objects.
//!
//! The pool connects without TLS. Reaching a database over an untrusted network
//! needs a later, explicit decision about TLS support.

pub mod backup;
mod error;
pub mod instance;
mod migrations;
mod object_store;
mod pool;
mod repositories;
mod repository;
pub mod start_guard;
mod version;
mod write_access;

pub use error::{ConnectFailure, DbError, MigrateFailure};
pub use migrations::{MIGRATOR, migrate};
pub use object_store::FileObjectStore;
pub use pool::{Database, DatabaseUrl, PoolOptions};
pub use repositories::{ImportTransaction, ImportedIdentity, WriteTransaction};
pub use repository::{
    ContentKeyBinding, Initialisation, InitialisationState, InstanceIdentity, TicketKeyGeneration,
};
pub use server_domain as domain;
pub use version::{
    NEWEST_TESTED_MAJOR, OLDEST_SUPPORTED_MAJOR, VersionVerdict, judge_server_version,
    read_server_version_num,
};
