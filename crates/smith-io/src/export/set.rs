//! SketchSmith — export file sets | v1.1.0 | Tuesday 15 December 2026
//!
//! OBJ and glTF write several files: the main file, a companion (`.mtl` or
//! `.bin`) and texture images in a textures folder. [`write_set`] writes them
//! as one: every new file first goes to a hidden temporary name, then each
//! is swapped in, the earlier file kept under a hidden backup name until all
//! are in place. A failure at any step puts the earlier export back as it
//! was.
//!
//! Before the swap a hidden note beside the main file lists each file and its
//! backup. If the program stops during the swap, the next export of that name
//! finds the note and puts the earlier export back before it starts.
//!
//! In a textures folder only files this format's list names are replaced or
//! removed (`.sketchsmith-obj`, `.sketchsmith-gltf`); a file the other
//! format lists is left for it, and any other file is never touched.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::IoError;

/// One export's files.
pub(crate) struct ExportSet<'a> {
    /// The textures folder.
    pub textures: &'a Path,
    /// This format's name for its list in the folder (`"obj"`, `"gltf"`).
    pub owner: &'a str,
    /// The other format sharing the folder's name.
    pub other: &'a str,
    /// Each texture image: file name in the folder, and its bytes.
    pub images: &'a [(String, Vec<u8>)],
    /// The companion and main files in the order they go in, the main file
    /// last: each with its bytes, or `None` to remove an earlier one.
    pub files: Vec<(PathBuf, Option<&'a [u8]>)>,
}

/// One file the export changes.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Step {
    /// The file.
    target: PathBuf,
    /// The new contents, staged under a hidden name; `None` removes it.
    new: Option<PathBuf>,
    /// The earlier file, kept under a hidden name until the export is done.
    backup: Option<PathBuf>,
}

/// The list of files an export wrote into a textures folder, one per format:
/// only files it names are ever removed or replaced.
pub(crate) fn manifest(dir: &Path, owner: &str) -> PathBuf {
    dir.join(format!(".sketchsmith-{owner}"))
}

/// The file names the `owner` format's list in `dir` holds (none when there
/// is no list).
pub(crate) fn owned(dir: &Path, owner: &str) -> Vec<String> {
    fs::read_to_string(manifest(dir, owner))
        .map(|t| {
            t.lines()
                .map(str::trim)
                .filter(|l| plain(l))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// A bare file name: no folder, not `.` or `..`.
fn plain(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != ".."
}

/// The note beside `main` listing an unfinished export's files.
fn note(main: &Path) -> PathBuf {
    let name = main
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    main.with_file_name(format!(".{name}.sketchsmith-export"))
}

/// The folder `path` sits in.
fn folder(path: &Path) -> &Path {
    match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    }
}

/// The file name of `path`.
fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Whether something (a file, folder or link) is at `path`.
fn present(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Whether a regular file (not a link) is at `path`.
fn is_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

/// Flushes `dir`'s entries to disk where the file system allows it.
fn sync_folder(dir: &Path) {
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

/// Writes `set` as one: see the module notes.
///
/// # Errors
/// [`IoError::NotOurs`] when a file in the way was not written by
/// SketchSmith, or a link or folder stands where a file goes;
/// [`IoError::Os`] when a file cannot be written (the earlier export is then
/// as it was).
pub(crate) fn write_set(set: &ExportSet<'_>) -> Result<(), IoError> {
    let Some((main, _)) = set.files.last() else {
        return Ok(());
    };
    let note = note(main);
    recover(&note, set)?;

    // Checked first, before anything is written.
    let textures = match fs::symlink_metadata(set.textures) {
        Ok(m) if m.is_dir() => true,
        Ok(_) if set.images.is_empty() => false,
        Ok(_) => return Err(IoError::NotOurs(set.textures.display().to_string())),
        Err(_) => false,
    };
    let (mine, theirs) = if textures {
        (
            owned(set.textures, set.owner),
            owned(set.textures, set.other),
        )
    } else {
        (Vec::new(), Vec::new())
    };
    for (name, _) in set.images {
        let p = set.textures.join(name);
        if !plain(name) || (present(&p) && !mine.contains(name) && !theirs.contains(name)) {
            return Err(IoError::NotOurs(p.display().to_string()));
        }
    }
    for (path, _) in &set.files {
        if present(path) && !is_file(path) {
            return Err(IoError::NotOurs(path.display().to_string()));
        }
    }

    // The new files, staged under hidden names.
    let made_folder = !textures && !set.images.is_empty();
    let mut steps: Vec<Step> = Vec::new();
    let staged = (|| -> Result<(), IoError> {
        if made_folder {
            fault()?;
            fs::create_dir_all(set.textures)?;
        }
        let listed: Vec<&str> = set.images.iter().map(|(n, _)| n.as_str()).collect();
        let list = listed.join("\n") + "\n";
        let mut new: Vec<(PathBuf, Option<&[u8]>)> = set
            .images
            .iter()
            .map(|(n, b)| (set.textures.join(n), Some(b.as_slice())))
            .collect();
        if textures {
            for n in mine
                .iter()
                .filter(|n| !theirs.contains(n) && !listed.contains(&n.as_str()))
            {
                new.push((set.textures.join(n), None));
            }
        }
        let list_path = manifest(set.textures, set.owner);
        if !set.images.is_empty() {
            new.push((list_path, Some(list.as_bytes())));
        } else if textures {
            new.push((list_path, None));
        }
        new.extend(set.files.iter().cloned());
        for (target, bytes) in new {
            let staged = match bytes {
                Some(bytes) => {
                    fault()?;
                    let (temp, mut f) = crate::create_temp(folder(&target), &name_of(&target))?;
                    steps.push(Step {
                        target: target.clone(),
                        new: Some(temp),
                        backup: None,
                    });
                    f.write_all(bytes)?;
                    f.sync_all()?;
                    continue;
                }
                None if is_file(&target) => None,
                None => continue,
            };
            steps.push(Step {
                target,
                new: staged,
                backup: None,
            });
        }
        // The earlier files, kept under hidden names: the files themselves
        // stay in place.
        for step in &mut steps {
            if is_file(&step.target) {
                fault()?;
                step.backup = Some(keep(&step.target)?);
            }
        }
        fault()?;
        crate::write_atomic(&note, &serde_json::to_vec(&steps).unwrap_or_default(), 0)?;
        Ok(())
    })();
    if let Err(e) = staged {
        if stopped() {
            return Err(e);
        }
        tidy(&steps);
        let _ = fs::remove_file(&note);
        if made_folder {
            let _ = fs::remove_dir(set.textures);
        }
        return Err(e);
    }

    // Swapped in, the main file last.
    let swapped = (|| -> Result<(), IoError> {
        for step in &steps {
            fault()?;
            match &step.new {
                Some(temp) => fs::rename(temp, &step.target)?,
                None => fs::remove_file(&step.target)?,
            }
        }
        sync_folder(set.textures);
        sync_folder(folder(main));
        // Done: once the note is gone the new export stands.
        fault()?;
        fs::remove_file(&note)?;
        Ok(())
    })();
    if let Err(e) = swapped {
        if stopped() {
            return Err(e);
        }
        // Put back; the note stays if that cannot be done, for the next try.
        if undo(&steps) {
            tidy(&steps);
            let _ = fs::remove_file(&note);
            if made_folder {
                let _ = fs::remove_dir(set.textures);
            }
        }
        return Err(e);
    }

    tidy(&steps);
    if !set.images.is_empty() || textures {
        // Removed only when empty: a folder still holding anything is kept.
        let _ = fs::remove_dir(set.textures);
    }
    Ok(())
}

/// A hidden copy of `path` beside it (a hard link where the file system
/// allows, else a copy), its name.
fn keep(path: &Path) -> std::io::Result<PathBuf> {
    let dir = folder(path);
    let name = name_of(path);
    let mut last = None;
    for _ in 0..16 {
        let backup = crate::fresh_name(dir, &name, "earlier");
        match fs::hard_link(path, &backup) {
            Ok(()) => return Ok(backup),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(_) => {
                let mut to = match fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&backup)
                {
                    Ok(f) => f,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        last = Some(e);
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                std::io::copy(&mut fs::File::open(path)?, &mut to)?;
                to.sync_all()?;
                return Ok(backup);
            }
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no backup name was free")))
}

/// Puts every file in `steps` back as it was before the export; whether all
/// went back.
fn undo(steps: &[Step]) -> bool {
    let mut ok = true;
    for step in steps.iter().rev() {
        let back = match &step.backup {
            Some(b) if is_file(b) => fs::rename(b, &step.target),
            Some(_) => Ok(()),
            // Nothing was there before: whatever the export put there goes.
            None if step.new.as_ref().is_some_and(|t| !is_file(t)) && is_file(&step.target) => {
                fs::remove_file(&step.target)
            }
            None => Ok(()),
        };
        ok &= back.is_ok();
    }
    ok
}

/// Removes the hidden staged files and backups still left from `steps`.
fn tidy(steps: &[Step]) {
    for step in steps {
        for p in [&step.new, &step.backup].into_iter().flatten() {
            if is_file(p) {
                let _ = fs::remove_file(p);
            }
        }
    }
}

/// Puts back an export stopped part way, if `note` is there: every file it
/// lists must be in the folder of the export's main file or its textures
/// folder, and every hidden name one SketchSmith makes; a note that is not is
/// left alone and refuses the export.
fn recover(note: &Path, set: &ExportSet<'_>) -> Result<(), IoError> {
    if !present(note) {
        return Ok(());
    }
    let refuse = || IoError::NotOurs(note.display().to_string());
    if !is_file(note) {
        return Err(refuse());
    }
    let steps: Vec<Step> = serde_json::from_slice(&fs::read(note)?).map_err(|_| refuse())?;
    let main_dir = set
        .files
        .last()
        .map(|(p, _)| folder(p))
        .unwrap_or(Path::new("."));
    let inside = |p: &Path, hidden: Option<&str>| {
        let dir = folder(p);
        let name = name_of(p);
        (dir == main_dir || dir == set.textures)
            && plain(&name)
            && hidden.is_none_or(|tag| name.starts_with('.') && name.contains(tag))
    };
    let fits = steps.iter().all(|s| {
        inside(&s.target, None)
            && s.new.as_deref().is_none_or(|t| inside(t, Some(".saving-")))
            && s.backup
                .as_deref()
                .is_none_or(|b| inside(b, Some(".earlier-")))
    });
    if !fits {
        return Err(refuse());
    }
    if !undo(&steps) {
        return Err(IoError::Os(std::io::Error::other(
            "an earlier export of this name stopped part way and could not be put back",
        )));
    }
    tidy(&steps);
    fs::remove_file(note)?;
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// Test faults: the step to stop at, whether to stop dead (as if the
    /// program were killed) rather than fail, and the steps counted so far.
    static FAULT: std::cell::Cell<(Option<usize>, bool, usize, bool)> =
        const { std::cell::Cell::new((None, false, 0, false)) };
}

/// A point where the export changes a file: in tests, where a fault can be
/// made to happen.
#[cfg(test)]
fn fault() -> std::io::Result<()> {
    FAULT.with(|f| {
        let (at, kill, n, _) = f.get();
        f.set((at, kill, n + 1, false));
        if at == Some(n) {
            f.set((at, kill, n + 1, kill));
            return Err(std::io::Error::other("test fault"));
        }
        Ok(())
    })
}

#[cfg(not(test))]
fn fault() -> std::io::Result<()> {
    Ok(())
}

/// Whether a test fault stopped the export dead (nothing is tidied).
#[cfg(test)]
fn stopped() -> bool {
    FAULT.with(|f| f.get().3)
}

#[cfg(not(test))]
fn stopped() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn root(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("smith-io-set-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn img(name: &str, b: &[u8]) -> (String, Vec<u8>) {
        (name.into(), b.to_vec())
    }

    /// Every file under `dir` and its bytes; hidden ones only with `hidden`.
    fn files(dir: &Path, hidden: bool) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                let name = name_of(&p);
                if p.is_dir() {
                    todo.push(p);
                } else if hidden || !name.starts_with('.') || name.starts_with(".sketchsmith-") {
                    let rel = p.strip_prefix(dir).unwrap().to_string_lossy().into_owned();
                    out.insert(rel, fs::read(&p).unwrap());
                }
            }
        }
        out
    }

    /// Sets the test fault: stop at step `at`, dead with `kill`.
    fn arm(at: Option<usize>, kill: bool) {
        FAULT.with(|f| f.set((at, kill, 0, false)));
    }

    /// Steps counted since [`arm`].
    fn counted() -> usize {
        FAULT.with(|f| f.get().2)
    }

    struct Version {
        images: Vec<(String, Vec<u8>)>,
        side: Option<Vec<u8>>,
        main: Vec<u8>,
    }

    fn write(dir: &Path, owner: &str, ext: &str, v: &Version) -> Result<(), IoError> {
        let tex = dir.join("box_textures");
        let side = dir.join(if ext == "obj" { "box.mtl" } else { "box.bin" });
        let main = dir.join(format!("box.{ext}"));
        write_set(&ExportSet {
            textures: &tex,
            owner,
            other: if owner == "obj" { "gltf" } else { "obj" },
            images: &v.images,
            files: vec![(side, v.side.as_deref()), (main, Some(&v.main))],
        })
    }

    fn versions() -> (Version, Version) {
        (
            Version {
                images: vec![img("oak.png", b"oak1"), img("tile.png", b"tile1")],
                side: Some(b"side1".to_vec()),
                main: b"main1".to_vec(),
            },
            Version {
                images: vec![img("oak.png", b"oak2"), img("slate.png", b"slate2")],
                side: None,
                main: b"main2".to_vec(),
            },
        )
    }

    #[test]
    fn a_failure_at_any_step_leaves_the_earlier_export_as_it_was() {
        for (owner, ext) in [("obj", "obj"), ("gltf", "gltf")] {
            let dir = root(&format!("fail-{ext}"));
            fs::write(dir.join("notes.txt"), b"mine").unwrap();
            let (v1, v2) = versions();
            arm(None, false);
            write(&dir, owner, ext, &v1).unwrap();
            let before = files(&dir, true);
            let mut at = 0;
            loop {
                arm(Some(at), false);
                let r = write(&dir, owner, ext, &v2);
                if counted() <= at {
                    // No fault was reached: the export went through.
                    r.unwrap();
                    break;
                }
                assert!(r.is_err(), "step {at}");
                assert_eq!(files(&dir, true), before, "{ext} step {at}");
                at += 1;
            }
            assert!(at > 8, "{ext}: only {at} steps");
            let after = files(&dir, true);
            assert_eq!(after["box_textures/oak.png"], b"oak2");
            assert!(!after.contains_key("box_textures/tile.png"));
            assert!(!after.contains_key("box.bin") && !after.contains_key("box.mtl"));
            assert_eq!(after[&format!("box.{ext}")], b"main2");
            assert_eq!(after["notes.txt"], b"mine");
            assert!(
                after
                    .keys()
                    .all(|k| !name_of(Path::new(k)).contains(".earlier-"))
            );
            arm(None, false);
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn an_export_stopped_dead_is_put_back_by_the_next() {
        let dir = root("kill");
        let (v1, v2) = versions();
        arm(None, false);
        write(&dir, "gltf", "gltf", &v1).unwrap();
        let old = files(&dir, false);
        let mut at = 0;
        loop {
            arm(Some(at), true);
            let r = write(&dir, "gltf", "gltf", &v2);
            if counted() <= at {
                r.unwrap();
                break;
            }
            // Stopped dead: the files are either the earlier export, or (once
            // the note is gone) the new one; never a mix.
            let now = files(&dir, false);
            let note_left = present(&note(&dir.join("box.gltf")));
            if note_left {
                // The next export finds the note and first puts back the
                // earlier export: here it fails straight after, so that is
                // what is left.
                arm(Some(0), false);
                assert!(write(&dir, "gltf", "gltf", &v2).is_err());
                assert_eq!(files(&dir, false), old, "step {at}");
                assert!(!present(&note(&dir.join("box.gltf"))));
            } else {
                assert!(now == old || now["box.gltf"] == b"main2", "step {at}");
            }
            // Back to the earlier export for the next round.
            arm(None, false);
            write(&dir, "gltf", "gltf", &v1).unwrap();
            assert_eq!(files(&dir, false), old);
            at += 1;
        }
        arm(None, false);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_link_where_a_companion_goes_refuses_the_export() {
        let dir = root("link");
        let elsewhere = dir.join("keep.txt");
        fs::write(&elsewhere, b"keep").unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join("box.mtl")).unwrap();
        let (v1, _) = versions();
        arm(None, false);
        assert!(matches!(
            write(&dir, "obj", "obj", &v1),
            Err(IoError::NotOurs(_))
        ));
        assert_eq!(fs::read(&elsewhere).unwrap(), b"keep");
        assert!(!dir.join("box.obj").exists() && !dir.join("box_textures").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_note_naming_files_elsewhere_is_never_followed() {
        let dir = root("note");
        let outside = root("note-outside");
        fs::write(outside.join("precious.txt"), b"p").unwrap();
        let steps = vec![Step {
            target: outside.join("precious.txt"),
            new: Some(dir.join(".x.saving-1")),
            backup: None,
        }];
        fs::write(
            note(&dir.join("box.obj")),
            serde_json::to_vec(&steps).unwrap(),
        )
        .unwrap();
        fs::write(dir.join(".x.saving-1"), b"").unwrap();
        let (v1, _) = versions();
        arm(None, false);
        assert!(matches!(
            write(&dir, "obj", "obj", &v1),
            Err(IoError::NotOurs(_))
        ));
        assert_eq!(fs::read(outside.join("precious.txt")).unwrap(), b"p");
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn obj_and_gltf_of_one_name_keep_their_own_and_shared_files() {
        let dir = root("both");
        arm(None, false);
        let obj = Version {
            images: vec![img("oak.png", b"o"), img("brick.png", b"b")],
            side: Some(b"mtl".to_vec()),
            main: b"obj".to_vec(),
        };
        let gltf = Version {
            images: vec![img("oak.png", b"o"), img("tile.png", b"t")],
            side: Some(b"bin".to_vec()),
            main: b"gltf".to_vec(),
        };
        write(&dir, "obj", "obj", &obj).unwrap();
        write(&dir, "gltf", "gltf", &gltf).unwrap();
        // glTF again without textures: the shared and OBJ files stay.
        write(
            &dir,
            "gltf",
            "gltf",
            &Version {
                images: vec![],
                ..gltf
            },
        )
        .unwrap();
        let now = files(&dir, false);
        assert_eq!(now["box_textures/oak.png"], b"o");
        assert_eq!(now["box_textures/brick.png"], b"b");
        assert!(!now.contains_key("box_textures/tile.png"));
        assert_eq!(now["box.obj"], b"obj");
        assert_eq!(now["box.mtl"], b"mtl");
        assert_eq!(now["box.gltf"], b"gltf");
        // And OBJ again without textures: the folder empties and goes.
        write(
            &dir,
            "obj",
            "obj",
            &Version {
                images: vec![],
                ..obj
            },
        )
        .unwrap();
        assert!(!dir.join("box_textures").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
