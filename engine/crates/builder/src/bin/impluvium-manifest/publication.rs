// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{io, path::Path};

use impluvium_platform::linux::output::{OutputPath, StagedFile};

use super::report::{Failure, check_cancellation};

pub(super) fn publish(
    manifest_path: &Path,
    manifest_bytes: &[u8],
    locator_path: &Path,
    locator_bytes: &[u8],
) -> Result<(), Failure> {
    check_cancellation()?;
    let manifest = OutputPath::open(manifest_path).map_err(Failure::output)?;
    let locator = OutputPath::open(locator_path).map_err(Failure::output)?;
    if manifest.same_name(&locator).map_err(Failure::output)? {
        return Err(Failure::options(
            "manifest and locator must have distinct output names",
        ));
    }
    manifest.require_vacant().map_err(Failure::output)?;
    locator.require_vacant().map_err(Failure::output)?;
    let staged_manifest = stage(&manifest, &locator, manifest_bytes)?;
    let staged_locator = stage(&locator, &manifest, locator_bytes)?;
    publish_staged(staged_manifest, staged_locator, || Ok(()))
}

fn publish_staged(
    mut manifest: StagedFile<'_>,
    mut locator: StagedFile<'_>,
    before_manifest: impl FnOnce() -> io::Result<()>,
) -> Result<(), Failure> {
    check_cancellation()?;
    locator.publish().map_err(Failure::output)?;
    // Make the locator name durable before exposing the manifest in either
    // output directory. This also covers a crash before the final sync.
    let publish_manifest = locator
        .sync_parent()
        .map_err(Failure::output)
        .and_then(|()| check_cancellation())
        .and_then(|()| before_manifest().map_err(Failure::output))
        .and_then(|()| manifest.publish().map_err(Failure::output));
    if let Err(error) = publish_manifest {
        return Err(rollback(&locator, error));
    }
    if let Err(error) =
        check_cancellation().and_then(|()| manifest.sync_parent().map_err(Failure::output))
    {
        // Keep the locator when removal of the manifest cannot be confirmed.
        return match manifest.remove_published() {
            Ok(()) => Err(rollback(&locator, error)),
            Err(cleanup) => Err(error.with_cleanup_error(cleanup)),
        };
    }
    Ok(())
}

fn stage<'a>(
    output: &'a OutputPath,
    other: &OutputPath,
    bytes: &[u8],
) -> Result<StagedFile<'a>, Failure> {
    check_cancellation()?;
    let file = output.stage(other).map_err(Failure::output)?;
    for mut block in bytes.chunks(64 * 1024) {
        while !block.is_empty() {
            check_cancellation()?;
            match file.write(block) {
                Ok(0) => return Err(Failure::output(io::Error::from(io::ErrorKind::WriteZero))),
                Ok(written) => block = block.split_at(written).1,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(Failure::output(error)),
            }
        }
    }
    check_cancellation()?;
    file.sync().map_err(Failure::output)?;
    Ok(file)
}

fn rollback(locator: &StagedFile<'_>, failure: Failure) -> Failure {
    match locator.remove_published() {
        Ok(()) => failure,
        Err(error) => failure.with_cleanup_error(error),
    }
}

#[cfg(test)]
#[path = "../../../tests/support/test_root.rs"]
mod test_root;

#[cfg(test)]
mod tests {
    use std::{fs, io};

    use super::{Failure, OutputPath, publish_staged, stage, test_root::TestRoot};

    #[test]
    fn failed_manifest_rename_rolls_back_the_published_locator() -> io::Result<()> {
        fail_manifest_rename(false)
    }

    #[test]
    fn rollback_preserves_a_replaced_locator() -> io::Result<()> {
        fail_manifest_rename(true)
    }

    fn fail_manifest_rename(replace_locator: bool) -> io::Result<()> {
        let manifest_dir = TestRoot::new()?;
        let locator_dir = TestRoot::new()?;
        let manifest_path = manifest_dir.0.join("manifest");
        let locator_path = locator_dir.0.join("locator");
        let manifest = OutputPath::open(&manifest_path)?;
        let locator = OutputPath::open(&locator_path)?;
        let staged_manifest = stage(&manifest, &locator, b"manifest").map_err(test_error)?;
        let staged_locator = stage(&locator, &manifest, b"locator").map_err(test_error)?;
        let mut fault_injected = false;
        let result = publish_staged(staged_manifest, staged_locator, || {
            assert_eq!(fs::read(&locator_path)?.as_slice(), b"locator");
            assert!(
                matches!(fs::symlink_metadata(&manifest_path), Err(error) if error.kind() == io::ErrorKind::NotFound)
            );
            if replace_locator {
                fs::remove_file(&locator_path)?;
                locator_dir.file("locator", b"replacement")?;
            }
            let staged = fs::read_dir(&manifest_dir.0)?
                .next()
                .transpose()?
                .ok_or_else(|| io::Error::other("missing staged manifest"))?;
            fs::remove_file(staged.path())?;
            fault_injected = true;
            Ok(())
        });
        assert!(fault_injected, "{result:?}");
        assert!(result.is_err());
        assert!(fs::read_dir(&manifest_dir.0)?.next().is_none());
        if replace_locator {
            assert_eq!(fs::read(locator_path)?.as_slice(), b"replacement");
        } else {
            assert!(fs::read_dir(&locator_dir.0)?.next().is_none());
        }
        Ok(())
    }

    fn test_error(error: Failure) -> io::Error {
        io::Error::other(format!("{error:?}"))
    }
}
