// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The folders of the library, read only.
//!
//! A folder may be on a drive that no longer answers, and nothing can end such a read. So each read
//! has a thread of its own, there is at most one per folder, and whoever asks waits only for so
//! long.

use std::collections::HashMap;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use server_domain::ports::sources::FolderProblem;
use tokio::sync::watch;
use tokio::time::Instant;

/// How long a drive has to answer. Sleeping disks need some seconds.
const PATIENCE: Duration = Duration::from_secs(30);

/// Longer ones do not fit into the index of the database.
const MAX_FOLDER_BYTES: usize = 1024;

/// Folders that systems and storage devices create by themselves.
const SYSTEM_FOLDERS: [&str; 5] = [
    "lost+found",
    "$RECYCLE.BIN",
    "System Volume Information",
    "@eaDir",
    "#recycle",
];

/// What lies directly in a folder.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Listing {
    /// Names of real folders, ordered without regard to case.
    pub(crate) folders: Vec<String>,
    /// Files, links, hidden entries and names that are no text.
    pub(crate) skipped: u64,
}

/// The library directory with the rule which folders in it may be a source.
#[derive(Debug, Clone)]
pub(crate) struct Library {
    pub(crate) directory: PathBuf,
    pub(crate) data_directory: PathBuf,
}

/// The entered folder in the form in which it is stored: absolute, without `.`, `..` and surplus
/// slashes. Does not touch the disk.
pub(crate) fn cleaned(entered: &str) -> Option<String> {
    let entered = entered.trim();
    let folder = match entered.trim_end_matches('/') {
        "" if entered.starts_with('/') => "/",
        folder => folder,
    };
    let plain = folder == "/"
        || folder.strip_prefix('/').is_some_and(|names| {
            names
                .split('/')
                .all(|name| !matches!(name, "" | "." | "..") && !name.contains('\0'))
        });
    (plain && folder.len() <= MAX_FOLDER_BYTES).then(|| folder.to_owned())
}

impl Library {
    /// Whether the folder is the library directory or in it, by its name alone.
    pub(crate) fn contains(&self, folder: &str) -> bool {
        cleaned(folder).as_deref() == Some(folder) && Path::new(folder).starts_with(&self.directory)
    }

    /// The real place of a folder. The library directory itself may be a link, because the operator
    /// chose it. Below it no link is followed, or the server would show what is elsewhere.
    fn locate(&self, folder: &str) -> Result<PathBuf, FolderProblem> {
        if !self.contains(folder) {
            return Err(FolderProblem::Outside);
        }
        let inside = Path::new(folder).strip_prefix(&self.directory);
        let inside = inside.map_err(|_| FolderProblem::Outside)?;
        let library = fs::canonicalize(&self.directory).map_err(|error| problem(&error))?;
        let data = fs::canonicalize(&self.data_directory).map_err(|error| problem(&error))?;
        // Before anything is looked up, so that the answer says nothing about the data directory.
        let place = library.join(inside);
        let library_in_data = library != data && library.starts_with(&data);
        if !library_in_data && (place.starts_with(&data) || data.starts_with(&place)) {
            return Err(FolderProblem::Outside);
        }
        let mut checked = library;
        for name in inside.components() {
            checked.push(name);
            let found = fs::symlink_metadata(&checked).map_err(|error| problem(&error))?;
            if found.is_symlink() {
                return Err(FolderProblem::Outside);
            }
        }
        Ok(place)
    }
}

fn problem(error: &io::Error) -> FolderProblem {
    match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => FolderProblem::NotFound,
        _ => FolderProblem::NotReadable,
    }
}

/// The part that touches the disk.
pub(crate) trait Disk: Send + Sync + 'static {
    /// All of the folder or nothing.
    fn read(&self, folder: &str) -> Result<Listing, FolderProblem>;
}

impl Disk for Library {
    fn read(&self, folder: &str) -> Result<Listing, FolderProblem> {
        let place = self.locate(folder)?;
        let mut listing = Listing::default();
        for entry in fs::read_dir(place).map_err(|error| problem(&error))? {
            let entry = entry.map_err(|_| FolderProblem::NotReadable)?;
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                // It was deleted just now.
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => return Err(FolderProblem::NotReadable),
            };
            match entry.file_name().into_string() {
                Ok(name) if SYSTEM_FOLDERS.contains(&name.as_str()) => {}
                Ok(name) if kind.is_dir() && !name.starts_with('.') => listing.folders.push(name),
                _ => listing.skipped += 1,
            }
        }
        listing
            .folders
            .sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
        Ok(listing)
    }
}

type Answer = Result<Arc<Listing>, FolderProblem>;

struct Read {
    thread: JoinHandle<()>,
    answer: watch::Receiver<Option<Answer>>,
    deadline: Instant,
}

/// Reads folders without ever waiting longer than the patience allows.
pub(crate) struct Reader {
    disk: Arc<dyn Disk>,
    patience: Duration,
    reads: Mutex<HashMap<String, Read>>,
}

impl Reader {
    pub(crate) fn new(disk: Arc<dyn Disk>) -> Self {
        Self {
            disk,
            patience: PATIENCE,
            reads: Mutex::default(),
        }
    }

    /// What lies in the folder now. Whoever asks during a read gets its answer, and once that read
    /// has taken too long, everybody hears so at once until it ends.
    pub(crate) async fn read(&self, folder: &str) -> Answer {
        let (mut answer, deadline) = self.start(folder)?;
        match tokio::time::timeout_at(deadline, answer.wait_for(Option::is_some)).await {
            Ok(Ok(answer)) => answer.clone().unwrap_or(Err(FolderProblem::NotReadable)),
            // The thread ended without an answer.
            Ok(Err(_)) => Err(FolderProblem::NotReadable),
            Err(_) => Err(FolderProblem::NoAnswer),
        }
    }

    fn start(
        &self,
        folder: &str,
    ) -> Result<(watch::Receiver<Option<Answer>>, Instant), FolderProblem> {
        let mut reads = self.reads.lock().unwrap_or_else(PoisonError::into_inner);
        reads.retain(|_, read| !read.thread.is_finished());
        if let Some(read) = reads.get(folder) {
            return Ok((read.answer.clone(), read.deadline));
        }
        let (sender, answer) = watch::channel(None);
        let (disk, name) = (Arc::clone(&self.disk), folder.to_owned());
        // Not a task of the runtime: that would wait for the drive before the server can stop.
        let thread = std::thread::Builder::new()
            .name("library".into())
            .spawn(move || {
                sender.send_replace(Some(disk.read(&name).map(Arc::new)));
            })
            .map_err(|_| FolderProblem::NotReadable)?;
        let read = Read {
            thread,
            answer: answer.clone(),
            deadline: Instant::now() + self.patience,
        };
        let deadline = read.deadline;
        reads.insert(folder.to_owned(), read);
        Ok((answer, deadline))
    }
}

/// The user and the group as which the server reads.
pub(crate) fn reads_as() -> (u32, u32) {
    #[cfg(unix)]
    // SAFETY: these calls have no preconditions and cannot fail.
    return unsafe { (libc::geteuid(), libc::getegid()) };
    #[cfg(not(unix))]
    (0, 0)
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    use super::*;
    use crate::scratch::Scratch;

    /// `library`, `data` and `elsewhere` side by side.
    fn tree(name: &str) -> (Scratch, Library, String) {
        let scratch = Scratch::new(name);
        let base = fs::canonicalize(scratch.path()).unwrap();
        for folder in [
            "library/nas/Portal",
            "library2",
            "data/objects",
            "elsewhere/Secret",
        ] {
            fs::create_dir_all(base.join(folder)).unwrap();
        }
        let library = Library {
            directory: base.join("library"),
            data_directory: base.join("data"),
        };
        (scratch, library, base.to_str().unwrap().to_owned())
    }

    fn folders(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn an_entered_folder_is_stored_in_one_form() {
        for (entered, stored) in [
            ("/library", "/library"),
            (" /library/nas/ ", "/library/nas"),
            ("/library//", "/library"),
            ("/", "/"),
            ("/library/My Games", "/library/My Games"),
        ] {
            assert_eq!(cleaned(entered).as_deref(), Some(stored), "{entered}");
        }
        let long = format!("/{}", "x".repeat(MAX_FOLDER_BYTES));
        for entered in [
            "",
            "library",
            "./library",
            "/library/../etc",
            "/library/.",
            "/library//nas",
            "/a\0b",
            &long,
        ] {
            assert_eq!(cleaned(entered), None, "{entered}");
        }
    }

    #[test]
    fn nothing_outside_the_library_is_read_or_revealed() {
        let (_scratch, library, base) = tree("folders-outside");
        symlink(format!("{base}/elsewhere"), format!("{base}/library/out")).unwrap();
        symlink(format!("{base}/nowhere"), format!("{base}/library/dead")).unwrap();
        symlink(format!("{base}/library/nas"), format!("{base}/library/in")).unwrap();
        for folder in [
            "/etc".into(),
            "/nowhere".into(),
            "/".into(),
            base.clone(),
            format!("{base}/library2"),
            format!("{base}/library3"),
            format!("{base}/data"),
            format!("{base}/library/../elsewhere"),
            format!("{base}/library/../nowhere"),
            format!("{base}/library/out"),
            format!("{base}/library/out/Secret"),
            format!("{base}/library/out/Nothing"),
            format!("{base}/library/dead"),
            format!("{base}/library/in"),
            format!("{base}/library/in/Portal"),
        ] {
            assert_eq!(
                library.read(&folder),
                Err(FolderProblem::Outside),
                "{folder}"
            );
        }
        for folder in ["library", "library/nas", "library/nas/Portal"] {
            assert!(
                library.read(&format!("{base}/{folder}")).is_ok(),
                "{folder}"
            );
        }
    }

    #[test]
    fn the_data_directory_is_no_source_unless_the_library_is_in_it() {
        let (_scratch, mut library, base) = tree("folders-data");
        library.directory = PathBuf::from(&base);
        for folder in ["", "/data", "/data/objects", "/data/nothing"] {
            let folder = format!("{base}{folder}");
            assert_eq!(
                library.read(&folder),
                Err(FolderProblem::Outside),
                "{folder}"
            );
        }
        assert!(library.read(&format!("{base}/library")).is_ok());
        // As it is without a setting.
        library.directory = PathBuf::from(format!("{base}/data/objects"));
        assert!(library.read(&format!("{base}/data/objects")).is_ok());
        assert_eq!(
            library.read(&format!("{base}/data")),
            Err(FolderProblem::Outside)
        );
    }

    #[test]
    fn the_library_directory_itself_may_be_a_link() {
        let (_scratch, mut library, base) = tree("folders-link");
        symlink(format!("{base}/library"), format!("{base}/games")).unwrap();
        library.directory = PathBuf::from(format!("{base}/games"));
        let listing = library.read(&format!("{base}/games/nas")).unwrap();
        assert_eq!(listing.folders, ["Portal"]);
        assert_eq!(
            library.read(&format!("{base}/library/nas")),
            Err(FolderProblem::Outside)
        );
    }

    #[test]
    fn only_real_folders_can_be_games() {
        let (_scratch, library, base) = tree("folders-listing");
        let nas = PathBuf::from(format!("{base}/library/nas"));
        for folder in ["beyond", "Älteres", ".hidden", "Half_Life"]
            .iter()
            .chain(&SYSTEM_FOLDERS)
        {
            fs::create_dir(nas.join(folder)).unwrap();
        }
        fs::create_dir(nas.join(OsStr::from_bytes(b"bad\xff"))).unwrap();
        fs::write(nas.join("archive.zip"), "").unwrap();
        symlink(nas.join("Portal"), nas.join("Link")).unwrap();
        let listing = library.read(nas.to_str().unwrap()).unwrap();
        assert_eq!(
            listing.folders,
            folders(&["beyond", "Half_Life", "Portal", "Älteres"])
        );
        assert_eq!(listing.skipped, 4);
    }

    #[test]
    fn a_folder_that_cannot_be_read_says_why() {
        use std::os::unix::fs::PermissionsExt;
        let (_scratch, library, base) = tree("folders-problems");
        fs::write(format!("{base}/library/file"), "").unwrap();
        for folder in ["library/gone", "library/file", "library/file/x"] {
            let answer = library.read(&format!("{base}/{folder}"));
            assert_eq!(answer, Err(FolderProblem::NotFound), "{folder}");
        }
        if reads_as().0 != 0 {
            let nas = format!("{base}/library/nas");
            fs::set_permissions(&nas, fs::Permissions::from_mode(0o000)).unwrap();
            let answers = [library.read(&nas), library.read(&format!("{nas}/Portal"))];
            fs::set_permissions(&nas, fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(answers, [const { Err(FolderProblem::NotReadable) }; 2]);
        }
    }

    /// A drive on which folders called `slow` answer only when they are told to.
    pub(crate) struct SlowDisk {
        pub(crate) reads: AtomicUsize,
        gate: Mutex<mpsc::Receiver<()>>,
    }

    impl SlowDisk {
        pub(crate) fn new() -> (Arc<Self>, mpsc::Sender<()>) {
            let (open, gate) = mpsc::channel();
            let disk = Self {
                reads: AtomicUsize::new(0),
                gate: Mutex::new(gate),
            };
            (Arc::new(disk), open)
        }
    }

    impl Disk for SlowDisk {
        fn read(&self, folder: &str) -> Result<Listing, FolderProblem> {
            if folder.ends_with("slow") {
                self.reads.fetch_add(1, Ordering::SeqCst);
                let _ = self.gate.lock().unwrap().recv();
            }
            Ok(Listing {
                folders: folders(&["Portal"]),
                skipped: 0,
            })
        }
    }

    impl Reader {
        pub(crate) fn with_patience(disk: Arc<dyn Disk>, patience: Duration) -> Self {
            Self {
                patience,
                ..Self::new(disk)
            }
        }
    }

    pub(crate) fn run<T>(future: impl Future<Output = T>) -> T {
        let mut runtime = tokio::runtime::Builder::new_current_thread();
        runtime.enable_all().build().unwrap().block_on(future)
    }

    #[test]
    fn a_drive_that_hangs_costs_one_thread_and_no_second_wait() {
        let (disk, open) = SlowDisk::new();
        let patience = Duration::from_millis(100);
        let reader = Reader::with_patience(Arc::clone(&disk) as _, patience);
        run(async {
            assert_eq!(
                reader.read("/library/slow").await,
                Err(FolderProblem::NoAnswer)
            );
            let asked = Instant::now();
            assert_eq!(
                reader.read("/library/slow").await,
                Err(FolderProblem::NoAnswer)
            );
            assert!(
                asked.elapsed() < patience,
                "the second answer comes at once"
            );
            assert!(reader.read("/library/other").await.is_ok());
            assert_eq!(disk.reads.load(Ordering::SeqCst), 1);

            // The drive is back: the late answer counts, and after that it is read again.
            open.send(()).unwrap();
            open.send(()).unwrap();
            for _ in 0..200 {
                if disk.reads.load(Ordering::SeqCst) == 2 {
                    break;
                }
                let _ = reader.read("/library/slow").await;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(disk.reads.load(Ordering::SeqCst), 2);
        });
    }

    #[test]
    fn whoever_asks_during_a_read_gets_the_same_answer() {
        let (disk, open) = SlowDisk::new();
        let reader = Reader::with_patience(Arc::clone(&disk) as _, Duration::from_secs(20));
        run(async {
            let first = reader.start("/library/slow").unwrap();
            let second = reader.start("/library/slow").unwrap();
            assert_eq!(first.1, second.1);
            let (third, ()) = tokio::join!(reader.read("/library/slow"), async {
                open.send(()).unwrap();
            });
            assert_eq!(third.unwrap().folders, ["Portal"]);
            assert!(second.0.borrow().is_some());
            assert_eq!(disk.reads.load(Ordering::SeqCst), 1);
        });
    }
}
