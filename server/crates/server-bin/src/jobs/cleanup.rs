// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The cleanups as jobs. An interrupted cleanup leaves nothing to undo, so the
//! job can simply run again.

use server_domain::ports::accounts::SessionCleanup;
use server_domain::ports::jobs::{JobFailure, JobLogLevel};
use server_domain::ports::objects::{CleanupLimit, Listing, ObjectCleanup};

use super::JobLog;

/// The names that a listing has, and how many more there are.
fn names(listing: &Listing) -> String {
    let more = listing.count - listing.first.len() as u64;
    let names = listing.first.join(", ");
    if more == 0 {
        names
    } else {
        format!("{names} and {more} more")
    }
}

/// What needs a person ends as a failure: objects that lost their files, and a
/// cleanup that the limit held back.
pub(super) async fn clean_up_objects(
    cleanup: &dyn ObjectCleanup,
    limit: CleanupLimit,
    log: &JobLog,
) -> Result<(), JobFailure> {
    let report = cleanup.clean_up(limit).await.map_err(|error| JobFailure {
        code: "cleanup_failed",
        title: "The cleanup did not finish",
        description: format!("The next one goes on where this one stopped. The cause: {error}."),
    })?;
    log.add(
        JobLogLevel::Info,
        &format!(
            "Unused objects moved to the trash: {}. Removed from the trash for good: {}.",
            report.trashed, report.removed
        ),
    );
    if report.unknown.count > 0 {
        log.add(
            JobLogLevel::Warn,
            &format!(
                "Files that belong to no object, which stay where they are: {}",
                names(&report.unknown)
            ),
        );
    }
    let held_back = report.held_back.map(|count| {
        let description = format!(
            "{count} objects are unused, which is more than a fifth of all. That can be a \
             mistake, so they stay until a person confirms the cleanup."
        );
        log.add(JobLogLevel::Warn, &description);
        JobFailure {
            code: "cleanup_held_back",
            title: "The cleanup needs a confirmation",
            description,
        }
    });
    if report.lost.count > 0 {
        log.add(
            JobLogLevel::Error,
            &format!("Objects without their file: {}", names(&report.lost)),
        );
        return Err(JobFailure {
            code: "objects_missing",
            title: "Files are missing",
            description: format!(
                "{} objects have lost their file. Restore the directories for objects from a \
                 backup.",
                report.lost.count
            ),
        });
    }
    held_back.map_or(Ok(()), Err)
}

/// Ended sessions open nothing, so this only keeps the table small.
pub(super) async fn clean_up_sessions(
    sessions: &dyn SessionCleanup,
    log: &JobLog,
) -> Result<(), JobFailure> {
    match sessions.remove_ended_sessions().await {
        Ok(removed) => {
            log.add(
                JobLogLevel::Info,
                &format!("Ended sessions removed: {removed}."),
            );
            Ok(())
        }
        Err(error) => Err(JobFailure {
            code: "cleanup_failed",
            title: "The cleanup did not finish",
            description: format!("The next one tries again. The cause: {error}."),
        }),
    }
}
