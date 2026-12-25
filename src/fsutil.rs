//! Files that appear complete or not at all.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use crate::{Error, Result};

/// A file that is written under a temporary name next to its destination and
/// moved into place by [`AtomicFile::commit`].
#[derive(Debug)]
pub struct AtomicFile {
    tmp: PathBuf,
    dest: PathBuf,
    force: bool,
}

impl AtomicFile {
    /// Creates a temporary file next to `dest`; fails if `dest` exists and `force` is false.
    pub fn create(dest: &Path, force: bool) -> Result<(Self, File)> {
        if !force && dest.symlink_metadata().is_ok() {
            return Err(already_exists(dest));
        }
        if dest.is_dir() {
            return Err(Error::at(dest, "is a folder"));
        }
        let dir = dest.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        for n in 0..1000 {
            let tmp = dir.join(format!(".mdpack-{}-{n}.part", std::process::id()));
            match OpenOptions::new().read(true).write(true).create_new(true).open(&tmp) {
                Ok(file) => return Ok((Self { tmp, dest: dest.to_owned(), force }, file)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    return Err(Error::at(dir, "the output folder does not exist"));
                }
                Err(e) => return Err(Error::at(dir, format!("cannot write here: {e}"))),
            }
        }
        Err(Error::at(dir, "too many leftover .mdpack-*.part files"))
    }

    /// Flushes to disk and renames. Dropping without commit removes the temporary file.
    pub fn commit(self, file: File) -> Result<()> {
        file.sync_all().map_err(|e| Error::at(&self.dest, e))?;
        drop(file); // Windows cannot rename open files
        if !self.force {
            // Unlike a rename, a hard link never replaces an existing file.
            match fs::hard_link(&self.tmp, &self.dest) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => return Err(already_exists(&self.dest)),
                Err(_) if self.dest.symlink_metadata().is_ok() => return Err(already_exists(&self.dest)),
                Err(_) => {} // no hard links here, e.g. on FAT
            }
        }
        fs::rename(&self.tmp, &self.dest).map_err(|e| {
            let hint = if self.dest.exists() { "; is it open in another program?" } else { "" };
            Error::at(&self.dest, format!("cannot write: {e}{hint}"))
        })
    }
}

impl Drop for AtomicFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.tmp); // already gone after a rename
    }
}

fn already_exists(path: &Path) -> Error {
    Error::at(path, "already exists (use --force to overwrite)")
}

/// `fs::canonicalize` without the `\\?\` prefix Windows adds. That prefix switches
/// off Win32 path normalisation, so joining `img/a.png` or `../a.png` onto it would
/// stop working.
pub fn canonical(p: &Path) -> io::Result<PathBuf> {
    let c = fs::canonicalize(p)?;
    if cfg!(windows)
        && let Some(plain) = c.to_str().and_then(strip_verbatim)
    {
        return Ok(PathBuf::from(plain));
    }
    Ok(c)
}

/// `\\?\C:\x` -> `C:\x`, `\\?\UNC\srv\share` -> `\\srv\share`; anything else -> `None`.
fn strip_verbatim(s: &str) -> Option<String> {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return Some(format!(r"\\{rest}"));
    }
    let rest = s.strip_prefix(r"\\?\")?;
    let b = rest.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':').then(|| rest.to_owned())
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A folder that is removed at the end of the test.
    #[derive(Debug)]
    pub struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("mdpack-unit-{}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(canonical(&p).unwrap())
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::TempDir;
    use super::*;
    use std::io::Write;

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<_> =
            fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }

    #[test]
    fn commit_publishes_and_drop_cleans_up() {
        let t = TempDir::new("atomic");
        let dest = t.0.join("out.bin");
        let (atomic, mut f) = AtomicFile::create(&dest, false).unwrap();
        f.write_all(b"one").unwrap();
        assert!(!dest.exists());
        atomic.commit(f).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"one");

        assert!(AtomicFile::create(&dest, false).is_err());
        let (atomic, f) = AtomicFile::create(&dest, true).unwrap();
        drop((atomic, f));
        assert_eq!(fs::read(&dest).unwrap(), b"one", "an aborted write changes nothing");

        let (atomic, mut f) = AtomicFile::create(&dest, true).unwrap();
        f.write_all(b"two").unwrap();
        atomic.commit(f).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"two");
        assert_eq!(names(&t.0), ["out.bin"]);
    }

    #[test]
    fn a_file_that_appears_meanwhile_is_not_overwritten() {
        let t = TempDir::new("race");
        let dest = t.0.join("out.bin");
        let (atomic, f) = AtomicFile::create(&dest, false).unwrap();
        fs::write(&dest, "theirs").unwrap();
        assert!(atomic.commit(f).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"theirs");
        assert_eq!(names(&t.0), ["out.bin"]);
    }

    #[test]
    fn missing_folder_is_explained() {
        let e = AtomicFile::create(Path::new("/nonexistent-dir/x.zip"), false).unwrap_err();
        assert!(e.to_string().contains("folder does not exist"), "{e}");
    }

    #[test]
    fn verbatim_prefix() {
        assert_eq!(strip_verbatim(r"\\?\C:\dir\a.md").as_deref(), Some(r"C:\dir\a.md"));
        assert_eq!(strip_verbatim(r"\\?\UNC\srv\share\a.md").as_deref(), Some(r"\\srv\share\a.md"));
        assert_eq!(strip_verbatim(r"\\?\Volume{1234}\a.md"), None);
        assert_eq!(strip_verbatim("/home/me/a.md"), None);
    }
}
