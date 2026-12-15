//! SketchSmith — suite section undo tests | v1.1.0 | Tuesday 15 December 2026
//!
//! The `SUITE_shared` root object changed inside a transaction is part of
//! that step: rolled back when the step fails, undone and redone with it,
//! and a step that changes nothing else is still a step.

use smith_geom::DVec3;
use smith_model::{Document, ModelError};

const PROFILES: &str = r#"{"profiles":[{"name":"Oak"}]}"#;

#[test]
fn a_suite_change_undoes_and_redoes_with_its_step() {
    let mut doc = Document::new();
    let before = doc.to_data();
    doc.transaction("Import", |d| {
        d.set_suite_shared(Some(PROFILES.into()));
        d.root_mut().add_line(DVec3::ZERO, DVec3::X)?;
        Ok(())
    })
    .unwrap();
    let after = doc.to_data();
    let rev = doc.revision();
    doc.undo().unwrap();
    assert_eq!(doc.to_data(), before);
    assert_eq!(doc.suite_shared(), None);
    assert_eq!(doc.revision(), 0);
    doc.redo().unwrap();
    assert_eq!(doc.to_data(), after);
    assert_eq!(doc.suite_shared(), Some(PROFILES));
    assert_eq!(doc.revision(), rev);
}

#[test]
fn a_failed_step_rolls_the_suite_back() {
    let mut doc = Document::new();
    doc.set_suite_shared(Some("{}".into()));
    let before = doc.to_data();
    let r: Result<(), _> = doc.transaction("Import", |d| {
        d.set_suite_shared(Some(PROFILES.into()));
        Err(ModelError::Refused("forced".into()))
    });
    assert!(r.is_err());
    assert_eq!(doc.to_data(), before);
    assert!(!doc.can_undo());
}

#[test]
fn a_suite_change_alone_is_a_step() {
    let mut doc = Document::new();
    doc.transaction("Profiles", |d| {
        d.set_suite_shared(Some(PROFILES.into()));
        Ok(())
    })
    .unwrap();
    assert!(doc.can_undo());
    doc.undo().unwrap();
    assert_eq!(doc.suite_shared(), None);
    // Setting the same table again changes nothing: no step.
    doc.set_suite_shared(Some(PROFILES.into()));
    doc.transaction("Same", |d| {
        d.set_suite_shared(Some(PROFILES.into()));
        Ok(())
    })
    .unwrap();
    assert_eq!(doc.undo_name(), None);
}
