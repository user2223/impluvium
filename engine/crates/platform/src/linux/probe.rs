// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    ffi::OsStr,
    io, process,
    sync::atomic::{AtomicU64, Ordering},
};

use cap_std::fs::{Dir, DirBuilder, DirBuilderExt, File, MetadataExt, OpenOptions};
use rustix::{
    fd::AsFd,
    fs::{self, AtFlags, Mode, OFlags, StatxFlags, Timespec, Timestamps},
    io::Errno,
};

use super::{Directory, PROBE_PREFIX, RealTree, errno, object_id, open_child};
use crate::{
    error::{Error, ErrorKind},
    tree::EntryName,
};

const UNSUPPORTED_FILESYSTEMS: [u32; 8] = [
    0x6969,      // NFS
    0x517b,      // SMB
    0xff53_4d42, // CIFS
    0xfe53_4d42, // SMB2
    0x5346_414f, // AFS
    0x6b41_4653, // AFS
    0x7461_636f, // OCFS2
    0x6573_5546, // FUSE
];

pub(crate) fn require_local_filesystem(filesystem_magic: u32) -> Result<(), Error> {
    if UNSUPPORTED_FILESYSTEMS.contains(&filesystem_magic) {
        return Err(Error::new(ErrorKind::NotAvailable));
    }
    Ok(())
}

/// File system and mount containing a held object.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MountInfo {
    /// Linux mount ID. Different mounts of the same volume have different IDs.
    pub id: u64,
    /// Linux statfs file-system type, expressed as a magic number.
    pub filesystem_magic: u32,
}

impl MountInfo {
    pub(super) fn read(fd: &impl AsFd) -> Result<Self, Error> {
        let stat = fs::statx(fd, "", AtFlags::EMPTY_PATH, StatxFlags::MNT_ID).map_err(errno)?;
        if !StatxFlags::from_bits_retain(stat.stx_mask).contains(StatxFlags::MNT_ID) {
            return Err(Error::new(ErrorKind::NotAvailable));
        }
        let stats = fs::fstatfs(fd).map_err(errno)?;
        Ok(Self {
            id: stat.stx_mnt_id,
            filesystem_magic: stats.f_type as u32,
        })
    }

    pub(super) fn differs_from(self, other: Self) -> bool {
        self.id != other.id
    }

    pub(super) fn require_local(self) -> Result<(), Error> {
        require_local_filesystem(self.filesystem_magic)
    }
}

/// Capabilities observed by exercising a temporary entry on the root mount.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RootProbe {
    pub mount: MountInfo,
    pub case_sensitive: bool,
    /// The smallest observed modification-time step in the sample.
    /// No step was observed if both ends of a two-second interval read back alike.
    pub timestamp_resolution_ns: Option<u64>,
    pub symlinks: bool,
}

impl RealTree {
    /// Report the mount and file-system type of the held root without writes.
    pub const fn root_mount(&self) -> MountInfo {
        self.mount
    }

    /// Report a mount boundary at one named entry without following a symbolic link.
    pub fn probe_mount_boundary(
        &self,
        parent: &Directory,
        name: &EntryName,
    ) -> Result<Option<MountInfo>, Error> {
        let parent = self.parent(parent, name)?;
        let fd = fs::openat(
            parent,
            name.as_os_str(),
            OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .map_err(errno)?;
        let mount = MountInfo::read(&fd)?;
        Ok(self.mount.differs_from(mount).then_some(mount))
    }

    /// Exercise case, timestamp and symlink capabilities on a writable root.
    /// Returns access and cleanup failures to the caller.
    pub fn probe_root(&self) -> Result<RootProbe, Error> {
        let root = &self.root.handle;
        let name = create_scratch(root)?;
        let result: Result<RootProbe, Error> = (|| {
            let fd = open_child(
                root,
                OsStr::new(&name),
                OFlags::PATH | OFlags::DIRECTORY,
                Mode::empty(),
            )?;
            let scratch = Dir::from_std_file(fd.into());
            let upper = name.to_ascii_uppercase();
            let case_sensitive = match root.symlink_metadata(&upper) {
                Ok(metadata) => object_id(&metadata) != object_id(&scratch.dir_metadata()?),
                Err(error) if error.kind() == io::ErrorKind::NotFound => true,
                Err(error) => return Err(error.into()),
            };
            let timestamp_resolution_ns = probe_timestamp(&scratch)?;
            let symlinks = probe_symlink(&scratch)?;
            Ok(RootProbe {
                mount: self.mount,
                case_sensitive,
                timestamp_resolution_ns,
                symlinks,
            })
        })();
        let cleanup = root.remove_dir(&name).map_err(Error::from);
        let probe = result?;
        cleanup?;
        Ok(probe)
    }
}

fn create_scratch(root: &Dir) -> Result<String, Error> {
    static NEXT: AtomicU64 = AtomicU64::new(0);

    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    for _ in 0..64 {
        let counter = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("{PROBE_PREFIX}{}-{counter}", process::id());
        match root.create_dir_with(&name, &builder) {
            Ok(()) => return Ok(name),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(Error::new(ErrorKind::AlreadyExists))
}

fn probe_timestamp(scratch: &Dir) -> Result<Option<u64>, Error> {
    const NAME: &str = "timestamp";
    let file = scratch.open_with(NAME, OpenOptions::new().write(true).create_new(true))?;
    let result = timestamp_step(&file);
    let cleanup = scratch.remove_file(NAME).map_err(Error::from);
    let step = result?;
    cleanup?;
    Ok(step)
}

fn timestamp_step(file: &File) -> Result<Option<u64>, Error> {
    const NANOSECONDS: i32 = 1_000_000_000;
    const BASE_SECONDS: i64 = 1_700_000_000;

    let observe = |offset: i32| -> Result<i128, Error> {
        let time = Timespec {
            tv_sec: BASE_SECONDS + i64::from(offset / NANOSECONDS),
            tv_nsec: (offset % NANOSECONDS).into(),
        };
        fs::futimens(
            file,
            &Timestamps {
                last_access: time,
                last_modification: time,
            },
        )
        .map_err(errno)?;
        let metadata = file.metadata()?;
        let seconds = i128::from(metadata.mtime()) - i128::from(BASE_SECONDS);
        Ok(seconds * i128::from(NANOSECONDS) + i128::from(metadata.mtime_nsec()))
    };
    let baseline = observe(0)?;
    let mut high = 2 * NANOSECONDS;
    let mut first_change = observe(high)?;
    if first_change == baseline {
        return Ok(None);
    }
    let mut low = 0;
    while high - low > 1 {
        let midpoint = low + (high - low) / 2;
        let observed = observe(midpoint)?;
        if observed == baseline {
            low = midpoint;
        } else {
            high = midpoint;
            first_change = observed;
        }
    }
    let step =
        u64::try_from(first_change.abs_diff(baseline)).map_err(|_| Error::new(ErrorKind::Io))?;
    Ok(Some(step))
}

fn probe_symlink(scratch: &Dir) -> Result<bool, Error> {
    const NAME: &str = "link";
    let supported = symlink_supported(fs::symlinkat("target", scratch, NAME))?;
    if supported {
        scratch.remove_file(NAME)?;
    }
    Ok(supported)
}

fn symlink_supported(result: rustix::io::Result<()>) -> Result<bool, Error> {
    match result {
        Ok(()) => Ok(true),
        Err(Errno::PERM | Errno::OPNOTSUPP | Errno::NOSYS) => Ok(false),
        Err(error) => Err(errno(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::{Errno, Error, ErrorKind, MountInfo, symlink_supported};

    #[test]
    fn symlink_probe_reports_unsupported_without_masking_access_denial() -> Result<(), Error> {
        assert!(symlink_supported(Ok(()))?);
        for error in [Errno::PERM, Errno::OPNOTSUPP, Errno::NOSYS] {
            assert!(!symlink_supported(Err(error))?);
        }
        assert_eq!(
            symlink_supported(Err(Errno::ACCESS))
                .err()
                .map(|error| error.kind()),
            Some(ErrorKind::PermissionDenied),
        );
        Ok(())
    }

    #[test]
    fn mount_boundaries_compare_mount_ids_even_on_the_same_filesystem() {
        let root = MountInfo {
            id: 10,
            filesystem_magic: 0xef53,
        };
        assert!(!root.differs_from(root));
        assert!(root.differs_from(MountInfo { id: 11, ..root }));
    }

    #[test]
    fn control_directories_reject_unsupported_filesystem_magic() {
        let mut mount = MountInfo {
            id: 10,
            filesystem_magic: 0xef53,
        };
        assert!(mount.require_local().is_ok());
        for magic in [
            0x6969,
            0x517b,
            0xff53_4d42,
            0xfe53_4d42,
            0x5346_414f,
            0x6b41_4653,
            0x7461_636f,
            0x6573_5546,
        ] {
            mount.filesystem_magic = magic;
            assert_eq!(
                mount.require_local().err().map(|error| error.kind()),
                Some(ErrorKind::NotAvailable),
            );
        }
    }
}
