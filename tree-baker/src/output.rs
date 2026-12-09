//! Staged output. A bake writes every file into a staging folder beside the output folder and
//! swaps the two in one step at the end, so a bake that stops early leaves the previous
//! output folder as it was. A bake replaces only an empty folder or the output of an earlier
//! bake, and one bake at a time writes an output folder.

use crate::error::BakeError;
use crate::sha256::sha256_hex;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

/// The file that marks a folder as the output of a bake. A bake refuses to replace a folder
/// that holds files and lacks this file.
pub const OUTPUT_MARKER_FILE: &str = ".tree-baker-output";

/// An output folder that is being written.
#[derive(Debug)]
pub struct StagedOutput {
    out_dir: PathBuf,
    stage_dir: PathBuf,
    _lock: OutputLock,
    digests: BTreeMap<String, String>,
    committed: bool,
}

fn io_error(path: &Path, error: std::io::Error) -> BakeError {
    BakeError::io(format!("{}: {error}", path.display()))
}

fn stage_prefix(name: &str) -> String {
    format!(".{name}.tree-baker-stage.")
}

#[cfg(unix)]
fn is_file_at(file: &File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (file.metadata(), fs::metadata(path)) {
        (Ok(held), Ok(named)) => held.dev() == named.dev() && held.ino() == named.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn is_file_at(_file: &File, path: &Path) -> bool {
    path.exists()
}

#[derive(Debug)]
struct OutputLock {
    path: PathBuf,
    _file: File,
}

impl OutputLock {
    fn take(path: PathBuf, out_dir: &Path) -> Result<Self, BakeError> {
        loop {
            let file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path)
                .map_err(|e| io_error(&path, e))?;
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => {
                    return Err(BakeError::io(format!(
                        "another bake is writing {}",
                        out_dir.display()
                    )));
                }
                Err(TryLockError::Error(e)) => return Err(io_error(&path, e)),
            }
            if is_file_at(&file, &path) {
                return Ok(Self { path, _file: file });
            }
        }
    }
}

impl Drop for OutputLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn is_replaceable(out_dir: &Path) -> Result<bool, BakeError> {
    if out_dir.join(OUTPUT_MARKER_FILE).is_file() {
        return Ok(true);
    }
    let mut entries = fs::read_dir(out_dir).map_err(|e| io_error(out_dir, e))?;
    Ok(entries.next().is_none())
}

#[cfg(target_os = "linux")]
fn exchange(stage_dir: &Path, out_dir: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    const AT_FDCWD: std::ffi::c_int = -100;
    const RENAME_EXCHANGE: std::ffi::c_uint = 2;

    unsafe extern "C" {
        fn renameat2(
            old_dir: std::ffi::c_int,
            old_path: *const std::ffi::c_char,
            new_dir: std::ffi::c_int,
            new_path: *const std::ffi::c_char,
            flags: std::ffi::c_uint,
        ) -> std::ffi::c_int;
    }

    let to_c = |path: &Path| {
        CString::new(path.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL byte in path"))
    };
    let (old, new) = (to_c(stage_dir)?, to_c(out_dir)?);
    let status = unsafe {
        renameat2(
            AT_FDCWD,
            old.as_ptr(),
            AT_FDCWD,
            new.as_ptr(),
            RENAME_EXCHANGE,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "linux"))]
fn exchange(_stage_dir: &Path, _out_dir: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "atomic folder exchange needs Linux",
    ))
}

impl StagedOutput {
    /// Starts a bake into `out_dir`. Removes a staging folder that a stopped bake left behind.
    /// Refuses to start while another bake writes the same output folder, and when `out_dir`
    /// holds files that no bake wrote.
    pub fn begin(out_dir: &Path) -> Result<Self, BakeError> {
        let name = out_dir
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .ok_or_else(|| {
                BakeError::io(format!("invalid output folder: {}", out_dir.display()))
            })?;
        let parent = match out_dir.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        if out_dir.exists() && !out_dir.is_dir() {
            return Err(BakeError::io(format!(
                "{} exists and is not a folder",
                out_dir.display()
            )));
        }
        let lock = OutputLock::take(parent.join(format!(".{name}.tree-baker-lock")), out_dir)?;
        if out_dir.exists() && !is_replaceable(out_dir)? {
            return Err(BakeError::io(format!(
                "{} holds files and has no {OUTPUT_MARKER_FILE} file: it is not the output of a bake, and a bake would replace it",
                out_dir.display()
            )));
        }
        let prefix = stage_prefix(name);
        let entries = fs::read_dir(&parent).map_err(|e| io_error(&parent, e))?;
        for entry in entries {
            let entry = entry.map_err(|e| io_error(&parent, e))?;
            let is_stale_stage = entry
                .file_name()
                .to_str()
                .and_then(|n| n.strip_prefix(&prefix))
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()));
            if is_stale_stage && entry.path().is_dir() {
                fs::remove_dir_all(entry.path()).map_err(|e| io_error(&entry.path(), e))?;
            }
        }
        let stage_dir = parent.join(format!("{prefix}{}", std::process::id()));
        fs::create_dir(&stage_dir).map_err(|e| io_error(&stage_dir, e))?;
        let marker = stage_dir.join(OUTPUT_MARKER_FILE);
        fs::write(&marker, b"").map_err(|e| io_error(&marker, e))?;
        Ok(Self {
            out_dir: out_dir.to_path_buf(),
            stage_dir,
            _lock: lock,
            digests: BTreeMap::new(),
            committed: false,
        })
    }

    /// Writes one file at `relative` inside the output and returns its SHA-256.
    pub fn write(&mut self, relative: &str, bytes: &[u8]) -> Result<String, BakeError> {
        let rel = Path::new(relative);
        let plain =
            !relative.is_empty() && rel.components().all(|c| matches!(c, Component::Normal(_)));
        if !plain {
            return Err(BakeError::io(format!("invalid output path: {relative}")));
        }
        if self.digests.contains_key(relative) {
            return Err(BakeError::io(format!(
                "output path written twice: {relative}"
            )));
        }
        let path = self.stage_dir.join(rel);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| io_error(dir, e))?;
        }
        let mut file = File::create(&path).map_err(|e| io_error(&path, e))?;
        file.write_all(bytes).map_err(|e| io_error(&path, e))?;
        file.sync_all().map_err(|e| io_error(&path, e))?;
        let digest = sha256_hex(bytes);
        self.digests.insert(relative.to_string(), digest.clone());
        Ok(digest)
    }

    /// Writes a shared file once at `relative`. Writing identical bytes again succeeds without
    /// rewriting; writing different bytes to the same path fails with an IO error.
    pub fn write_shared(&mut self, relative: &str, bytes: &[u8]) -> Result<String, BakeError> {
        let digest = sha256_hex(bytes);
        if let Some(existing) = self.digests.get(relative) {
            if *existing == digest {
                return Ok(digest);
            }
            return Err(BakeError::io(format!(
                "shared output path written with different bytes: {relative}"
            )));
        }
        self.write(relative, bytes)
    }

    /// The SHA-256 of each file written so far, by relative path.
    pub fn digests(&self) -> &BTreeMap<String, String> {
        &self.digests
    }

    /// Puts the staged files in place of the output folder in one step.
    pub fn commit(mut self) -> Result<(), BakeError> {
        if let Ok(dir) = File::open(&self.stage_dir) {
            let _ = dir.sync_all();
        }
        if self.out_dir.exists() {
            if !is_replaceable(&self.out_dir)? {
                return Err(BakeError::io(format!(
                    "{} holds files and has no {OUTPUT_MARKER_FILE} file at the end of the bake: it is not replaced",
                    self.out_dir.display()
                )));
            }
            exchange(&self.stage_dir, &self.out_dir).map_err(|e| io_error(&self.out_dir, e))?;
            fs::remove_dir_all(&self.stage_dir).map_err(|e| io_error(&self.stage_dir, e))?;
        } else {
            fs::rename(&self.stage_dir, &self.out_dir).map_err(|e| io_error(&self.out_dir, e))?;
        }
        self.committed = true;
        if let Some(parent) = self.out_dir.parent()
            && let Ok(dir) = File::open(parent)
        {
            let _ = dir.sync_all();
        }
        Ok(())
    }
}

impl Drop for StagedOutput {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_dir_all(&self.stage_dir);
        }
    }
}
