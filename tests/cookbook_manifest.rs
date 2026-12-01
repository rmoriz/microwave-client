use std::path::{Path, PathBuf};

use microwave_knife::cookbook::{build_manifest, load_metadata, Chefignore};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cookbook/simple")
}

#[test]
fn missing_or_invalid_metadata_is_actionable() {
    let dir = tempfile::tempdir().unwrap();
    let error = load_metadata(dir.path()).unwrap_err().to_string();
    assert!(error.contains("metadata.json"), "{error}");

    std::fs::write(dir.path().join("metadata.json"), r#"{"name":"x"}"#).unwrap();
    let error = load_metadata(dir.path()).unwrap_err().to_string();
    assert!(error.contains("version"), "{error}");

    std::fs::write(
        dir.path().join("metadata.json"),
        r#"{"name":"bad name","version":"1.0.0"}"#,
    )
    .unwrap();
    let error = load_metadata(dir.path()).unwrap_err().to_string();
    assert!(error.contains("name"), "{error}");
}

#[test]
fn metadata_parses_name_version_and_dependencies() {
    let metadata = load_metadata(&fixture()).unwrap();
    assert_eq!(metadata.name, "simple");
    assert_eq!(metadata.version, "1.0.0");
    assert_eq!(
        metadata.dependencies.get("base").map(String::as_str),
        Some(">= 2.0.0")
    );
}

#[test]
fn chefignore_matches_like_the_plan() {
    let ignore = Chefignore::from_dir(&fixture());
    assert!(ignore.ignored(Path::new("scratch.swp")));
    assert!(ignore.ignored(Path::new("nested/scratch.swp")));
    assert!(ignore.ignored(Path::new("test/drop.rb")));
    assert!(!ignore.ignored(Path::new("test/keep.rb")));
    assert!(ignore.ignored(Path::new("a/tmp/x")));
    assert!(!ignore.ignored(Path::new("recipes/default.rb")));
}

#[test]
fn manifest_names_specificity_and_ignores() {
    let manifest = build_manifest(&fixture()).unwrap();
    let by_path = |path: &str| {
        manifest
            .files
            .iter()
            .find(|file| file.path == path)
            .unwrap_or_else(|| panic!("missing manifest entry for {path}"))
    };

    let root = by_path("metadata.json");
    assert_eq!(root.name, "root_files/metadata.json");
    assert_eq!(root.specificity, "default");

    let recipe = by_path("recipes/default.rb");
    assert_eq!(recipe.name, "recipes/default.rb");
    assert_eq!(recipe.specificity, "default");

    let file = by_path("files/default/app.conf");
    assert_eq!(file.name, "files/app.conf");
    assert_eq!(file.specificity, "default");

    let root_file = by_path("files/root.conf");
    assert_eq!(root_file.name, "files/root.conf");
    assert_eq!(root_file.specificity, "root_default");

    let template = by_path("templates/nginx/x.erb");
    assert_eq!(template.name, "templates/x.erb");
    assert_eq!(template.specificity, "nginx");

    for ignored in ["scratch.swp", "test/drop.rb", "a/tmp/x"] {
        assert!(
            !manifest.files.iter().any(|file| file.path == ignored),
            "{ignored} should be ignored"
        );
    }
    assert!(manifest.checksums.contains_key(&recipe.checksum));
}

#[cfg(unix)]
#[test]
fn broken_symlinks_are_reported() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("metadata.json"),
        r#"{"name":"broken","version":"1.0.0"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("files/default")).unwrap();
    std::os::unix::fs::symlink(
        dir.path().join("missing"),
        dir.path().join("files/default/broken"),
    )
    .unwrap();

    let error = build_manifest(dir.path()).unwrap_err().to_string();
    assert!(error.contains("broken"), "{error}");
    assert!(error.contains("symlink"), "{error}");
}
