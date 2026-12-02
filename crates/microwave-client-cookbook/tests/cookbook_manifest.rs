use std::path::{Path, PathBuf};

use microwave_client_cookbook::{build_manifest, load_metadata, Chefignore};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/cookbook/simple")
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

#[test]
fn top_level_dot_directories_and_uploaded_marker_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("metadata.json"),
        r#"{"name":"dots","version":"1.0.0"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join(".git/objects")).unwrap();
    std::fs::write(dir.path().join(".git/config"), "secret").unwrap();
    std::fs::create_dir_all(dir.path().join(".venv/bin")).unwrap();
    std::fs::write(dir.path().join(".venv/bin/python"), "x").unwrap();
    std::fs::write(dir.path().join(".uploaded-cookbook-version.json"), "{}").unwrap();
    std::fs::write(dir.path().join("keep.txt"), "keep").unwrap();

    let manifest = build_manifest(dir.path()).unwrap();
    let paths: Vec<&str> = manifest
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    assert!(
        !paths.iter().any(|path| path.starts_with(".git/")),
        "{paths:?}"
    );
    assert!(
        !paths.iter().any(|path| path.starts_with(".venv/")),
        "{paths:?}"
    );
    assert!(
        !paths.contains(&".uploaded-cookbook-version.json"),
        "{paths:?}"
    );
    assert!(paths.contains(&"keep.txt"), "{paths:?}");
}

#[test]
fn a_parent_chefignore_is_used_when_the_cookbook_has_none() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("chefignore"), "vendor/\n").unwrap();
    let cookbook = root.path().join("cookbook");
    std::fs::create_dir_all(cookbook.join("vendor")).unwrap();
    std::fs::write(cookbook.join("vendor/lib.rb"), "x").unwrap();
    std::fs::write(cookbook.join("keep.rb"), "x").unwrap();
    std::fs::write(
        cookbook.join("metadata.json"),
        r#"{"name":"cookbook","version":"1.0.0"}"#,
    )
    .unwrap();

    let ignore = Chefignore::from_dir(&cookbook);
    assert!(ignore.ignored(Path::new("vendor/lib.rb")));
    assert!(!ignore.ignored(Path::new("keep.rb")));
}

#[test]
fn a_negation_inside_an_ignored_directory_is_honoured() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".chefignore"), "tmp/\n!tmp/keep\n").unwrap();
    std::fs::create_dir_all(dir.path().join("tmp")).unwrap();
    std::fs::write(dir.path().join("tmp/keep"), "keep").unwrap();
    std::fs::write(dir.path().join("tmp/drop"), "drop").unwrap();
    std::fs::write(
        dir.path().join("metadata.json"),
        r#"{"name":"negation","version":"1.0.0"}"#,
    )
    .unwrap();

    let manifest = build_manifest(dir.path()).unwrap();
    let paths: Vec<&str> = manifest
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    assert!(paths.contains(&"tmp/keep"), "{paths:?}");
    assert!(!paths.contains(&"tmp/drop"), "{paths:?}");
}

#[test]
fn metadata_without_name_uses_the_directory_name() {
    let dir = tempfile::tempdir().unwrap();
    let cookbook = dir.path().join("inferred_name");
    std::fs::create_dir_all(&cookbook).unwrap();
    std::fs::write(cookbook.join("metadata.json"), r#"{"version":"1.0.0"}"#).unwrap();
    let metadata = load_metadata(&cookbook).unwrap();
    assert_eq!(metadata.name, "inferred_name");
}
