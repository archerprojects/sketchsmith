//! # smith-io
//!
//! SketchSmith — file input and output | v1.1.0 | Tuesday 15 December 2026
//!
//! The native `.glb` format with the `SKETCHSMITH_model` extension,
//! and later all importers (glTF, OBJ, STL, DAE, SVG, and `.skp` through
//! `smith-skp`) and all exporters (OBJ, STL, 3MF, glTF, DXF, STEP, PDF, SVG,
//! PNG).
//!
//! Built so far:
//! * [`native`] — encode and decode the native file ([`write_glb`],
//!   [`read_glb`]);
//! * [`save`] — write a file atomically: to a temporary file in the same
//!   folder, flushed to disk, then renamed over the target, so a crash or a
//!   full disk never leaves a half-written model in place of the old one;
//! * [`open`] — read a file from disk;
//! * [`textures`] — import a PNG or JPEG as a material's image
//!   ([`load_image`]) and decode one for display ([`decode_for_display`]);
//! * [`export`] — model exports: OBJ with its MTL file and textures, STL,
//!   3MF, plain glTF, STEP and 3D DXF; hidden-line drawings of a view with their
//!   dimensions and text, as PDF, SVG and 2D DXF; PNG pictures;
//! * [`import`] — model imports: OBJ with its MTL file and images, STL,
//!   DAE (COLLADA) with its groups, components and materials, SVG
//!   drawings as lines, curves and filled faces, and other programs' glTF
//!   (`.gltf` and `.glb`) with its nodes, shared meshes and materials.
//!
//! Dependency rule: never depends on `smith-render`; PNG view export renders through
//! a trait supplied by the binary.

mod error;
pub mod export;
mod glb;
pub mod import;
pub mod native;
pub mod owner;
pub mod textures;
mod xml;

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

pub use error::IoError;
pub use native::{NativeFile, Opened, SavedAxes, SavedView, read_glb, write_glb, write_parts};
pub use textures::{DisplayImage, MAX_DISPLAY_SIDE, decode_for_display, load_image};

/// The native file extension, without the dot.
pub const NATIVE_EXTENSION: &str = "glb";

/// Saves `file` to `path` as a native `.glb`, atomically.
///
/// # Errors
/// [`IoError::Os`] when the folder cannot be written; [`IoError::TooLarge`].
pub fn save(path: &Path, file: &NativeFile) -> Result<(), IoError> {
    let bytes = write_glb(file)?;
    write_atomic(path, &bytes, 0)
}

/// Saves a document, view, axes and mode (`present`: Present mode) to
/// `path` as a native `.glb`, atomically (as [`save`], without building a
/// [`NativeFile`]). No backup is kept.
///
/// # Errors
/// As [`save`].
pub fn save_parts(
    path: &Path,
    document: &smith_model::Document,
    view: Option<&SavedView>,
    axes: Option<&SavedAxes>,
    present: bool,
) -> Result<(), IoError> {
    save_parts_with_backups(path, document, view, axes, present, 0)
}

/// As [`save_parts`], keeping up to `backups` earlier versions of `path`
/// beside it, as Blender does with its Save Versions setting: the file being
/// replaced becomes `name.glb1`, an existing `name.glb1` becomes `name.glb2`,
/// and so on; the oldest beyond `backups` is deleted. 0 keeps none.
///
/// # Errors
/// As [`save`].
pub fn save_parts_with_backups(
    path: &Path,
    document: &smith_model::Document,
    view: Option<&SavedView>,
    axes: Option<&SavedAxes>,
    present: bool,
    backups: u32,
) -> Result<(), IoError> {
    let bytes = write_parts(document, view, axes, present)?;
    write_atomic(path, &bytes, backups)
}

/// The path of backup `n` of `path`: the file name with `n` appended
/// (`bracket.glb` → `bracket.glb1`).
pub fn backup_path(path: &Path, n: u32) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(n.to_string());
    PathBuf::from(name)
}

/// Opens a native `.glb` file.
///
/// # Errors
/// [`IoError::Os`], [`IoError::NotGlb`], [`IoError::Foreign`] or
/// [`IoError::Damaged`].
pub fn open(path: &Path) -> Result<Opened, IoError> {
    let bytes = fs::read(path)?;
    read_glb(&bytes)
}

/// Writes `bytes` to a new temporary file beside `path`, flushes it to disk,
/// then renames it over `path` in one step (and flushes the folder, so the
/// rename itself survives a power cut). The temporary file's name is not
/// predictable and it is created fresh, never opened through an existing name
/// or link. With `backups` above 0 the existing file is first copied to backup
/// 1 (see [`save_parts_with_backups`]): `path` itself stays in place until the
/// new file replaces it, so it is never missing. On failure the temporary
/// file is removed and `path` is as it was.
fn write_atomic(path: &Path, bytes: &[u8], backups: u32) -> Result<(), IoError> {
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "model.glb".into());
    let (temp, mut f) = create_temp(dir, &name)?;
    let result = (|| -> std::io::Result<()> {
        f.write_all(bytes)?;
        f.sync_all()?;
        if backups > 0 && fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
            rotate_backups(path, backups)?;
        }
        fs::rename(&temp, path)?;
        if let Ok(d) = fs::File::open(dir) {
            // Not every file system supports syncing a folder; ignore that.
            let _ = d.sync_all();
        }
        Ok(())
    })();
    drop(f);
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    Ok(result?)
}

/// Creates a new temporary file in `dir` for saving `name`: its name carries
/// the process, the time and a counter, and it is created only if nothing of
/// that name exists (a file or a link there is never opened).
pub(crate) fn create_temp(dir: &Path, name: &str) -> std::io::Result<(PathBuf, fs::File)> {
    let mut last = None;
    for _ in 0..16 {
        let temp = fresh_name(dir, name, "saving");
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
        {
            Ok(f) => return Ok((temp, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no temporary file name was free")))
}

/// A hidden name in `dir` for a working copy of `name`, marked `tag`: it
/// carries the process, the time and a counter, so it is not predictable and
/// never repeats. The caller still creates it only if nothing is there.
pub(crate) fn fresh_name(dir: &Path, name: &str, tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(
        ".{name}.{tag}-{}-{nanos:x}-{n}",
        std::process::id()
    ))
}

/// Shifts the backups of `path` up by one (`.glb1` → `.glb2` …, dropping the
/// one beyond `backups`), then makes backup 1 a copy of `path` (a hard link
/// where the file system allows, else a copy). `path` itself is not moved.
fn rotate_backups(path: &Path, backups: u32) -> std::io::Result<()> {
    for n in (1..backups).rev() {
        let from = backup_path(path, n);
        if from.exists() {
            fs::rename(&from, backup_path(path, n + 1))?;
        }
    }
    let first = backup_path(path, 1);
    match fs::remove_file(&first) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    if fs::hard_link(path, &first).is_err() {
        fs::copy(path, &first)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(p: &Path) -> Vec<u8> {
        fs::read(p).unwrap()
    }

    #[test]
    fn backups_rotate_like_blender() {
        let dir = std::env::temp_dir().join(format!("smith-io-backups-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bracket.glb");
        for bytes in [b"a", b"b", b"c", b"d"] {
            write_atomic(&path, bytes, 2).unwrap();
        }
        assert_eq!(read(&path), b"d");
        assert_eq!(read(&dir.join("bracket.glb1")), b"c");
        assert_eq!(read(&dir.join("bracket.glb2")), b"b");
        assert!(!dir.join("bracket.glb3").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn backing_up_leaves_the_file_in_place() {
        let dir = std::env::temp_dir().join(format!("smith-io-inplace-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cup.glb");
        fs::write(&path, b"old").unwrap();
        rotate_backups(&path, 2).unwrap();
        // The file is never moved away: it is there, unchanged, beside its backup.
        assert_eq!(read(&path), b"old");
        assert_eq!(read(&dir.join("cup.glb1")), b"old");
        write_atomic(&path, b"new", 2).unwrap();
        assert_eq!(read(&path), b"new");
        assert_eq!(read(&dir.join("cup.glb1")), b"old");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_link_where_the_old_temporary_name_was_is_never_followed() {
        let dir = std::env::temp_dir().join(format!("smith-io-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let sentinel = dir.join("sentinel.txt");
        fs::write(&sentinel, b"keep").unwrap();
        // Before 1.9.1 the temporary name was predictable: a link planted there
        // must not be written through.
        let planted = dir.join(format!(".vase.glb.saving-{}", std::process::id()));
        std::os::unix::fs::symlink(&sentinel, &planted).unwrap();
        let path = dir.join("vase.glb");
        write_atomic(&path, b"model", 1).unwrap();
        assert_eq!(read(&path), b"model");
        assert_eq!(read(&sentinel), b"keep");
        // No temporary file is left behind; the planted link is untouched.
        let left: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".saving-"))
            .collect();
        assert_eq!(
            left,
            vec![planted.file_name().unwrap().to_string_lossy().into_owned()]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn temporary_names_are_never_reused() {
        let dir = std::env::temp_dir().join(format!("smith-io-temps-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let a = create_temp(&dir, "x.glb").unwrap().0;
        let b = create_temp(&dir, "x.glb").unwrap().0;
        assert_ne!(a, b);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_backups_when_off() {
        let dir = std::env::temp_dir().join(format!("smith-io-nobackup-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ring.glb");
        write_atomic(&path, b"a", 0).unwrap();
        write_atomic(&path, b"b", 0).unwrap();
        assert_eq!(read(&path), b"b");
        assert!(!dir.join("ring.glb1").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
