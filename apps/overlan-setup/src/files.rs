//! Copying the program files into place.
//!
//! Every file is written under a temporary name next to its destination and
//! only then renamed over it, so a failure while writing never leaves a
//! half-written executable behind, and the window in which files are missing
//! or mixed is as short as possible.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};

/// Suffix of the temporary names.
const TEMP_SUFFIX: &str = ".new";

/// `ERROR_ACCESS_DENIED`, `ERROR_SHARING_VIOLATION` and `ERROR_LOCK_VIOLATION`:
/// what Windows reports for a file that is running or open elsewhere.
const IN_USE_CODES: [i32; 3] = [5, 32, 33];

/// A file to install.
#[derive(Debug, Clone, Copy)]
pub struct PayloadFile {
    /// File name inside the install directory.
    pub name: &'static str,
    /// Contents.
    pub bytes: &'static [u8],
}

/// A file written under its temporary name, waiting to replace its target.
#[derive(Debug)]
pub struct Staged {
    temp: PathBuf,
    target: PathBuf,
}

impl Staged {
    /// The temporary file.
    pub fn temp(&self) -> &Path {
        &self.temp
    }

    /// The file it will replace.
    pub fn target(&self) -> &Path {
        &self.target
    }
}

/// Writes `name` into `dir` under a temporary name.
///
/// # Errors
///
/// The file cannot be created or written.
pub fn stage_bytes(dir: &Path, name: &str, bytes: &[u8]) -> Result<Staged> {
    let staged = Staged {
        temp: dir.join(format!("{name}{TEMP_SUFFIX}")),
        target: dir.join(name),
    };
    write_new(&staged.temp, bytes)
        .with_context(|| format!("cannot write {}", staged.temp.display()))
        .inspect_err(|_| discard(std::slice::from_ref(&staged)))?;
    Ok(staged)
}

/// Writes every file into `dir` under a temporary name. On failure the
/// temporary files written so far are removed.
///
/// # Errors
///
/// A file cannot be written (disk full, directory not writable).
pub fn stage(dir: &Path, files: &[PayloadFile]) -> Result<Vec<Staged>> {
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let mut staged = Vec::with_capacity(files.len());
    for file in files {
        match stage_bytes(dir, file.name, file.bytes) {
            Ok(one) => staged.push(one),
            Err(error) => {
                discard(&staged);
                return Err(error);
            }
        }
    }
    Ok(staged)
}

/// Copies an existing file next to its destination under a temporary name.
///
/// # Errors
///
/// `from` cannot be read or the copy cannot be written.
pub fn stage_copy(from: &Path, dir: &Path, name: &str) -> Result<Staged> {
    let bytes = fs::read(from).with_context(|| format!("cannot read {}", from.display()))?;
    stage_bytes(dir, name, &bytes)
}

/// Suffix of a replaced file that was still in use and was moved aside; it
/// is deleted when possible (now, or by the next installation).
const ASIDE_SUFFIX: &str = ".old";

/// Renames every staged file over its target.
///
/// A target that is in use (a program that just closed can hold its file
/// for a moment, and antivirus scans hold files too) is retried until
/// its `patience` runs out, calling `before_retry` first (to close what holds
/// it). Then, since Windows lets a file in use be renamed but not replaced,
/// it is moved aside and the new file takes its name.
///
/// # Errors
///
/// A target cannot be replaced; the message says which file and, when the
/// cause is a file that is in use, that Overlan must be closed. The staged
/// files that were not renamed are removed.
pub fn commit(staged: &[Staged], patience: Duration, mut before_retry: impl FnMut()) -> Result<()> {
    for (index, file) in staged.iter().enumerate() {
        let deadline = Instant::now() + patience;
        let aside = aside_path(&file.target);
        let _ = fs::remove_file(&aside);
        loop {
            match fs::rename(&file.temp, &file.target) {
                Ok(()) => break,
                Err(error) if is_in_use(&error) && Instant::now() < deadline => {
                    std::thread::sleep(RETRY_EVERY);
                    before_retry();
                }
                Err(error) if is_in_use(&error) && file.target.is_file() => {
                    if replace_in_use(file, &aside).is_ok() {
                        let _ = fs::remove_file(&aside);
                        break;
                    }
                    discard(&staged[index..]);
                    return Err(replace_error(&file.target, &error));
                }
                Err(error) => {
                    discard(&staged[index..]);
                    return Err(replace_error(&file.target, &error));
                }
            }
        }
    }
    Ok(())
}

/// Moves a target in use to `aside` and gives its name to the new file.
fn replace_in_use(file: &Staged, aside: &Path) -> io::Result<()> {
    fs::rename(&file.target, aside)?;
    // The new file can be the one that is held: then the old one comes back,
    // or the program would be gone.
    fs::rename(&file.temp, &file.target).inspect_err(|_| {
        let _ = fs::rename(aside, &file.target);
    })
}

/// Pause between attempts to replace a file in use.
const RETRY_EVERY: Duration = Duration::from_millis(500);

fn aside_path(target: &Path) -> PathBuf {
    let mut name = target.as_os_str().to_owned();
    name.push(ASIDE_SUFFIX);
    PathBuf::from(name)
}

/// Removes staged files that were not committed. Missing files are fine.
pub fn discard(staged: &[Staged]) {
    for file in staged {
        let _ = fs::remove_file(&file.temp);
    }
}

/// Whether `error` means the file is in use by a running program.
pub fn is_in_use(error: &io::Error) -> bool {
    error
        .raw_os_error()
        .is_some_and(|code| IN_USE_CODES.contains(&code))
}

fn replace_error(target: &Path, error: &io::Error) -> anyhow::Error {
    if is_in_use(error) {
        anyhow!(
            "{} is in use. Close Overlan (and any program using it) and run the installer again. ({error})",
            target.display()
        )
    } else {
        anyhow!("cannot replace {}: {error}", target.display())
    }
}

/// The `cmd.exe` arguments that wait about two seconds and then delete `dir`
/// with everything in it. A running program cannot delete its own file, so
/// the uninstaller (which lives in `dir`) hands the job to a process that
/// outlives it.
///
/// Both programs are named by absolute path inside `system_dir` (never found
/// through `PATH` or the current directory, which an administrator process
/// must not trust). `None` when `dir` contains a character that `cmd.exe`
/// would interpret (`"` or `%`), in which case the folder is left behind.
pub fn delayed_removal_arguments(system_dir: &Path, dir: &Path) -> Option<String> {
    let dir = dir.display().to_string();
    if dir.contains(['"', '%']) {
        return None;
    }
    let ping = system_dir.join("ping.exe").display().to_string();
    // `/s` makes `cmd` strip exactly the outer pair of quotes.
    Some(format!(
        r#"/d /s /c ""{ping}" -n 3 127.0.0.1 >nul & rmdir /s /q "{dir}"""#
    ))
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    // `create` truncates a leftover from an interrupted run.
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // panicking is how tests fail
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A fresh directory under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "overlan-setup-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const FILES: [PayloadFile; 2] = [
        PayloadFile {
            name: "a.exe",
            bytes: b"first",
        },
        PayloadFile {
            name: "b.dll",
            bytes: b"second",
        },
    ];

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn staging_writes_temporary_names_and_creates_the_directory() {
        let root = TempDir::new();
        let dir = root.0.join("Program Files").join("Overlan");
        let staged = stage(&dir, &FILES).unwrap();
        assert_eq!(names(&dir), ["a.exe.new", "b.dll.new"]);
        assert_eq!(fs::read(staged[0].temp()).unwrap(), b"first");
        assert_eq!(staged[1].target(), dir.join("b.dll"));
    }

    #[test]
    fn commit_replaces_existing_files() {
        let root = TempDir::new();
        fs::write(root.0.join("a.exe"), b"old").unwrap();
        fs::write(root.0.join("unrelated.txt"), b"keep").unwrap();
        commit(&stage(&root.0, &FILES).unwrap(), Duration::ZERO, || {}).unwrap();
        assert_eq!(names(&root.0), ["a.exe", "b.dll", "unrelated.txt"]);
        assert_eq!(fs::read(root.0.join("a.exe")).unwrap(), b"first");
        assert_eq!(fs::read(root.0.join("b.dll")).unwrap(), b"second");
        assert_eq!(fs::read(root.0.join("unrelated.txt")).unwrap(), b"keep");
    }

    #[cfg(windows)]
    #[test]
    fn a_file_in_use_is_retried_until_it_is_released() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = TempDir::new();
        fs::write(root.0.join("a.exe"), b"old").unwrap();
        // Held open without delete sharing: it can be neither replaced nor
        // renamed until released (like an image just after its process ended).
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1) // FILE_SHARE_READ
            .open(root.0.join("a.exe"))
            .unwrap();
        let mut held = Some(held);
        let mut retries = 0;
        commit(&stage(&root.0, &FILES).unwrap(), Duration::from_secs(10), || {
            retries += 1;
            if retries == 3 {
                held = None;
            }
        })
        .unwrap();
        assert!(retries >= 3);
        assert_eq!(fs::read(root.0.join("a.exe")).unwrap(), b"first");
        assert_eq!(names(&root.0), ["a.exe", "b.dll"]);
    }

    #[test]
    fn a_leftover_from_an_interrupted_run_is_overwritten() {
        let root = TempDir::new();
        fs::write(root.0.join("a.exe.new"), b"half-written garbage that is longer").unwrap();
        commit(&stage(&root.0, &FILES).unwrap(), Duration::ZERO, || {}).unwrap();
        assert_eq!(fs::read(root.0.join("a.exe")).unwrap(), b"first");
    }

    #[test]
    fn a_failed_commit_leaves_no_temporary_files_and_names_the_file() {
        let root = TempDir::new();
        // A directory in the way makes the rename fail on every platform.
        fs::create_dir(root.0.join("b.dll")).unwrap();
        fs::write(root.0.join("b.dll").join("inside"), b"x").unwrap();
        let error = commit(&stage(&root.0, &FILES).unwrap(), Duration::ZERO, || {}).unwrap_err();
        assert!(error.to_string().contains("b.dll"), "{error}");
        // The first file was already replaced; nothing temporary remains.
        assert_eq!(names(&root.0), ["a.exe", "b.dll"]);
    }

    #[test]
    fn a_target_moved_aside_comes_back_when_the_new_file_cannot_take_its_place() {
        let root = TempDir::new();
        fs::write(root.0.join("a.exe"), b"old").unwrap();
        // The new file cannot be renamed (an antivirus scan holds it; here
        // it is gone, which fails the same way on every platform).
        let file = Staged {
            temp: root.0.join("a.exe.new"),
            target: root.0.join("a.exe"),
        };
        assert!(replace_in_use(&file, &aside_path(&file.target)).is_err());
        assert_eq!(names(&root.0), ["a.exe"]);
        assert_eq!(fs::read(root.0.join("a.exe")).unwrap(), b"old");
    }

    #[test]
    fn staging_a_copy_reads_the_source() {
        let root = TempDir::new();
        let source = root.0.join("source.exe");
        fs::write(&source, b"self").unwrap();
        let dir = root.0.join("dest");
        fs::create_dir(&dir).unwrap();
        let staged = stage_copy(&source, &dir, "overlan-setup.exe").unwrap();
        commit(&[staged], Duration::ZERO, || {}).unwrap();
        assert_eq!(fs::read(dir.join("overlan-setup.exe")).unwrap(), b"self");
    }

    #[test]
    fn discard_ignores_missing_files() {
        let root = TempDir::new();
        let staged = stage(&root.0, &FILES).unwrap();
        discard(&staged);
        discard(&staged);
        assert_eq!(names(&root.0).len(), 0);
    }

    #[test]
    fn delayed_removal_quotes_both_paths() {
        let arguments = delayed_removal_arguments(
            Path::new(r"C:\Windows\System32"),
            Path::new(r"C:\Program Files\Overlan"),
        )
        .unwrap();
        assert!(arguments.starts_with("/d /s /c \"\"C:"), "{arguments}");
        assert!(
            arguments.contains(r#"ping.exe" -n 3 127.0.0.1 >nul & rmdir /s /q "C:\Program Files\Overlan"""#)
        );
        assert!(arguments.ends_with("Overlan\"\""), "{arguments}");
    }

    #[test]
    fn delayed_removal_refuses_paths_cmd_would_interpret() {
        let system = Path::new(r"C:\Windows\System32");
        assert!(delayed_removal_arguments(system, Path::new(r"C:\100%\Overlan")).is_none());
        assert!(delayed_removal_arguments(system, Path::new("C:\\a\"b")).is_none());
    }

    #[test]
    fn in_use_errors_are_recognised() {
        for code in [5, 32, 33] {
            assert!(is_in_use(&io::Error::from_raw_os_error(code)), "{code}");
        }
        assert!(!is_in_use(&io::Error::from_raw_os_error(2)));
        assert!(!is_in_use(&io::Error::other("no code")));
        let message = replace_error(Path::new("a.exe"), &io::Error::from_raw_os_error(32)).to_string();
        assert!(
            message.contains("a.exe is in use") && message.contains("Close Overlan"),
            "{message}"
        );
    }
}
