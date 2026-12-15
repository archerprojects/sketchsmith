//! SketchSmith — suite profiles brought in by an import | v1.1.0 | Tuesday 15 December 2026
//!
//! A file's `SUITE_shared` material profiles (SUITE_FORMAT §2) joined to the
//! model's, losing none:
//!
//! * **The model has none:** it takes the file's root as it is.
//! * **The model has some:** each of the file's profiles that is the same as
//!   one of the model's, value for value, is that one; any other is added to
//!   the end of the model's list. Two that share a name but differ are both
//!   kept, and counted.
//! * **Each part's profile** is moved to its place in the model's list. One
//!   that names no profile in the file is dropped and counted.
//! * **A part with no profile** uses the file's `default_profile`; when the
//!   model's default is another, the part is given the file's default
//!   outright, so it keeps the profile it had.
//! * **The root's other settings** stay the model's; one the file has
//!   differently is noted. A model root that cannot be read is kept as it
//!   is, and the parts' profiles are dropped and counted.

use serde_json::{Map, Value};

/// How a file's profiles join the model's.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ProfileMerge {
    /// The model's new `SUITE_shared` root, when it changes.
    pub root: Option<String>,
    /// The model's place of each of the file's profiles.
    map: Vec<u32>,
    /// The profile a part with none of its own is given.
    fill: Option<u32>,
    /// Profiles added to the model's list.
    pub added: usize,
    /// Of those, ones sharing a name with one of the model's.
    pub same_name: usize,
    /// Whether the file's other root settings differ from the model's.
    pub settings_kept: bool,
}

/// The root's fields that are not the profiles.
const PROFILE_FIELDS: [&str; 3] = ["profiles", "default_profile", "version"];

/// `text` as a JSON object, if it is one.
fn object(text: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str(text) {
        Ok(Value::Object(o)) => Some(o),
        _ => None,
    }
}

/// The `profiles` list of `root`.
fn profiles(root: &Map<String, Value>) -> Vec<Value> {
    root.get("profiles")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The `default_profile` of `root`, if it names one of `count` profiles.
fn default_of(root: &Map<String, Value>, count: usize) -> Option<u32> {
    root.get("default_profile")
        .and_then(Value::as_u64)
        .filter(|d| (*d as usize) < count)
        .and_then(|d| u32::try_from(d).ok())
}

/// Joins the file's root `file` to the model's `model` (see the module
/// documentation).
pub(crate) fn merge(model: Option<&str>, file: Option<&str>) -> ProfileMerge {
    let Some(file_root) = file.and_then(object) else {
        return ProfileMerge::default();
    };
    let theirs = profiles(&file_root);
    let identity = || {
        (0..theirs.len())
            .filter_map(|i| u32::try_from(i).ok())
            .collect()
    };
    let Some(model) = model else {
        // The model has none: the file's root is carried as it is.
        return ProfileMerge {
            root: file.map(str::to_owned),
            map: identity(),
            ..ProfileMerge::default()
        };
    };
    // A model root that cannot be read is kept as it is; nothing can be
    // placed in it.
    let Some(mut own_root) = object(model) else {
        return ProfileMerge::default();
    };
    let ours = profiles(&own_root);
    let mut list = ours.clone();
    let mut merge = ProfileMerge::default();
    for p in &theirs {
        let at = match list.iter().position(|q| q == p) {
            Some(i) => i,
            None => {
                let name = p.get("name");
                if name.is_some() && ours.iter().any(|q| q.get("name") == name) {
                    merge.same_name += 1;
                }
                list.push(p.clone());
                merge.added += 1;
                list.len() - 1
            }
        };
        merge.map.push(u32::try_from(at).unwrap_or(u32::MAX));
    }
    let own_default = default_of(&own_root, ours.len());
    let file_default =
        default_of(&file_root, theirs.len()).and_then(|d| merge.part(Some(d)).ok()?);
    if file_default != own_default {
        merge.fill = file_default;
    }
    merge.settings_kept = file_root
        .iter()
        .filter(|(k, _)| !PROFILE_FIELDS.contains(&k.as_str()))
        .any(|(k, v)| own_root.get(k) != Some(v));
    if merge.added > 0 {
        own_root.insert("profiles".into(), Value::Array(list));
        merge.root = Some(Value::Object(own_root).to_string());
    }
    merge
}

impl ProfileMerge {
    /// The model's profile for a part whose profile in the file is `p`:
    /// `Err` when `p` names no profile in the file.
    pub(crate) fn part(&self, p: Option<u32>) -> Result<Option<u32>, ()> {
        match p {
            None => Ok(self.fill),
            Some(i) => self.map.get(i as usize).copied().map(Some).ok_or(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OAK: &str = r#"{"name":"Oak","min_wall_mm":2.0}"#;
    const ASH: &str = r#"{"name":"Ash","min_wall_mm":1.5}"#;
    const PINE: &str = r#"{"name":"Pine","min_wall_mm":1.0}"#;

    fn root(profiles: &[&str], default: Option<u32>) -> String {
        format!(
            r#"{{"version":1,"profiles":[{}],"default_profile":{}}}"#,
            profiles.join(","),
            default.map_or("null".into(), |d| d.to_string())
        )
    }

    fn names(root: &str) -> Vec<String> {
        profiles(&object(root).unwrap())
            .iter()
            .map(|p| p["name"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_model_with_none_takes_the_files_root() {
        let file = root(&[OAK, ASH], Some(1));
        let m = merge(None, Some(&file));
        assert_eq!(m.root.as_deref(), Some(file.as_str()));
        assert_eq!(m.part(Some(1)), Ok(Some(1)));
        assert_eq!(m.part(None), Ok(None));
        assert_eq!(m.part(Some(2)), Err(()));
        assert_eq!(m.added, 0);
    }

    #[test]
    fn the_same_table_changes_nothing() {
        let own = root(&[OAK, ASH], None);
        // Spaced and ordered differently: the same values.
        let file = r#"{ "profiles": [ {"min_wall_mm": 2.0, "name": "Oak"},
            {"name": "Ash", "min_wall_mm": 1.5} ], "default_profile": null, "version": 1 }"#;
        let m = merge(Some(&own), Some(file));
        assert_eq!(m.root, None);
        assert_eq!(
            (m.part(Some(0)), m.part(Some(1))),
            (Ok(Some(0)), Ok(Some(1)))
        );
        assert!(!m.settings_kept);
    }

    #[test]
    fn other_profiles_are_added_and_parts_moved_to_them() {
        let own = root(&[OAK], None);
        let file = root(&[PINE, OAK, ASH], None);
        let m = merge(Some(&own), Some(&file));
        assert_eq!(names(m.root.as_deref().unwrap()), ["Oak", "Pine", "Ash"]);
        assert_eq!(m.part(Some(0)), Ok(Some(1)));
        assert_eq!(m.part(Some(1)), Ok(Some(0)));
        assert_eq!(m.part(Some(2)), Ok(Some(2)));
        assert_eq!((m.added, m.same_name), (2, 0));
    }

    #[test]
    fn a_profile_sharing_a_name_but_not_its_values_is_kept_too() {
        let own = root(&[OAK], None);
        let thicker = r#"{"name":"Oak","min_wall_mm":3.0}"#;
        let m = merge(Some(&own), Some(&root(&[thicker], None)));
        assert_eq!(names(m.root.as_deref().unwrap()), ["Oak", "Oak"]);
        assert_eq!(m.part(Some(0)), Ok(Some(1)));
        assert_eq!((m.added, m.same_name), (1, 1));
    }

    #[test]
    fn a_reference_to_no_profile_is_refused() {
        let own = root(&[OAK], None);
        let m = merge(Some(&own), Some(&root(&[ASH], None)));
        assert_eq!(m.part(Some(1)), Err(()));
        // A file with no suite root: any reference names nothing.
        let none = merge(Some(&own), None);
        assert_eq!(none.part(Some(0)), Err(()));
        assert_eq!(none.part(None), Ok(None));
    }

    #[test]
    fn a_part_keeps_the_files_default_when_the_models_differs() {
        let own = root(&[OAK], Some(0));
        let m = merge(Some(&own), Some(&root(&[ASH], Some(0))));
        assert_eq!(m.part(None), Ok(Some(1)));
        // The same default: nothing to give.
        let same = merge(Some(&own), Some(&root(&[OAK], Some(0))));
        assert_eq!(same.part(None), Ok(None));
        // The model's default stays the model's.
        let r = object(m.root.as_deref().unwrap()).unwrap();
        assert_eq!(r["default_profile"], 0);
    }

    #[test]
    fn the_models_other_settings_are_kept_and_a_difference_noted() {
        let own = r#"{"version":1,"profiles":[],"note":"ours"}"#;
        let file = r#"{"version":1,"profiles":[],"note":"theirs"}"#;
        let m = merge(Some(own), Some(file));
        assert!(m.settings_kept);
        assert_eq!(m.root, None);
        let alike = merge(Some(own), Some(own));
        assert!(!alike.settings_kept);
    }
}
