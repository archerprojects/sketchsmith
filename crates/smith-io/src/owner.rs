//! SketchSmith — the owner check | v1.1.0 | Tuesday 15 December 2026
//!
//! Which application a `.glb` belongs to: the suite's applications each
//! keep their model in an extension of their own, listed in
//! `extensionsUsed`. Opening a file holding another suite application's
//! extension asks whether to open it there or import it here as meshes; a
//! `.glb` with none is another program's (the Made by Another Program
//! question).
//!
//! Only the file's 20-byte header and its JSON chunk are read, so the
//! check costs nothing on a large file.

use std::io::Read;
use std::path::Path;

use serde_json::Value;

use crate::error::IoError;
use crate::native::EXTENSION;

/// SculptWerks' model extension.
pub const SCULPTWERKS: &str = "SCULPTWERKS_model";

/// `.glb`'s magic, "glTF", as a little-endian word.
const MAGIC: u32 = 0x4654_6C67;
/// A `.glb` JSON chunk's type.
const CHUNK_JSON: u32 = 0x4E4F_534A;

/// Whose a `.glb` file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// Ours: open it.
    SketchSmith,
    /// SculptWerks': open it there, or import it here as meshes.
    SculptWerks,
    /// Another program's: import it as meshes.
    Other,
}

impl Owner {
    /// The application's name, for the question; `None` for [`Owner::Other`].
    pub fn app_name(self) -> Option<&'static str> {
        match self {
            Owner::SketchSmith => Some("SketchSmith"),
            Owner::SculptWerks => Some("SculptWerks"),
            Owner::Other => None,
        }
    }
}

/// The question for another suite application's file, as the suite words
/// it.
pub fn question(app: &str) -> String {
    format!("This is a {app} file. Open it in {app}, or import it here as meshes?")
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Whose the `.glb` file at `path` is.
///
/// # Errors
/// [`IoError::Os`] when it cannot be read; [`IoError::Damaged`] when it is
/// not a GLB file.
pub fn owner(path: &Path) -> Result<Owner, IoError> {
    let mut file = std::fs::File::open(path)?;
    let mut head = [0u8; 20];
    file.read_exact(&mut head)
        .map_err(|_| IoError::Damaged("too short for a GLB file".into()))?;
    if u32_at(&head, 0) != MAGIC || u32_at(&head, 16) != CHUNK_JSON {
        return Err(IoError::Damaged("not a GLB file".into()));
    }
    let len = u64::from(u32_at(&head, 12));
    // A JSON chunk cannot be longer than the file holding it.
    if len > file.metadata()?.len().saturating_sub(20) {
        return Err(IoError::Damaged(
            "the JSON chunk runs past the end of the file".into(),
        ));
    }
    let mut json = Vec::new();
    file.take(len).read_to_end(&mut json)?;
    if json.len() as u64 != len {
        return Err(IoError::Damaged(
            "the JSON chunk runs past the end of the file".into(),
        ));
    }
    owner_of_json(&json)
}

/// Whose a `.glb` file is, from its JSON chunk.
///
/// # Errors
/// [`IoError::Damaged`] for JSON that cannot be read.
pub fn owner_of_json(json: &[u8]) -> Result<Owner, IoError> {
    let doc: Value = serde_json::from_slice(json)
        .map_err(|e| IoError::Damaged(format!("unreadable JSON ({e})")))?;
    let used: Vec<&str> = doc["extensionsUsed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    Ok(if used.contains(&EXTENSION) {
        Owner::SketchSmith
    } else if used.contains(&SCULPTWERKS) {
        Owner::SculptWerks
    } else {
        Owner::Other
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_sorted_by_their_extension() {
        let d = std::env::temp_dir().join(format!("sketchsmith-owner-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let ours = d.join("ours.glb");
        let file = crate::NativeFile::default();
        std::fs::write(&ours, crate::write_glb(&file).unwrap()).unwrap();
        let plain = d.join("plain.glb");
        std::fs::write(
            &plain,
            crate::glb::write(br#"{"asset":{"version":"2.0"}}"#, &[]).unwrap(),
        )
        .unwrap();
        let werks = d.join("werks.glb");
        std::fs::write(
            &werks,
            crate::glb::write(
                br#"{"asset":{"version":"2.0"},"extensionsUsed":["SCULPTWERKS_model"]}"#,
                &[],
            )
            .unwrap(),
        )
        .unwrap();
        let junk = d.join("junk.glb");
        std::fs::write(&junk, b"not a glb at all, not at all").unwrap();
        assert_eq!(owner(&ours).unwrap(), Owner::SketchSmith);
        assert_eq!(owner(&plain).unwrap(), Owner::Other);
        assert_eq!(owner(&werks).unwrap(), Owner::SculptWerks);
        assert!(owner(&junk).is_err());
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(Owner::SculptWerks.app_name(), Some("SculptWerks"));
        assert_eq!(
            question("SculptWerks"),
            "This is a SculptWerks file. Open it in SculptWerks, or import it here as meshes?"
        );
    }
}
