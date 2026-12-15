//! SketchSmith — release metadata check | v1.1.0 | Tuesday 15 December 2026
//!
//! The version the workspace builds is the one the README and the AppStream
//! metainfo name: the README's version line, end line and example bundle
//! name, and the newest release in the metainfo's list.

use std::path::Path;

/// `name` from the repository root, as text.
fn read(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn the_readme_and_metainfo_name_the_workspace_version() {
    let version = env!("CARGO_PKG_VERSION");

    let readme = read("README.md");
    assert!(
        readme.contains(&format!("**Version:** {version} — ")),
        "README version line is not {version}"
    );
    assert!(
        readme.contains(&format!("*End README.md — version {version} — ")),
        "README end line is not {version}"
    );
    assert!(
        readme.contains(&format!("SketchSmith-{version}-x86_64.flatpak")),
        "README's bundle name is not {version}"
    );

    let metainfo = read("packaging/flatpak/io.github.archerprojects.SketchSmith.metainfo.xml");
    let newest = metainfo
        .split("<release ")
        .nth(1)
        .and_then(|r| r.split("version=\"").nth(1))
        .and_then(|v| v.split('"').next())
        .expect("a release in the metainfo");
    assert_eq!(newest, version, "the metainfo's newest release");
}
