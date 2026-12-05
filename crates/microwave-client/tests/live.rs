#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
//! Live integration against a running Chef-compatible server.
//!
//! Set `MW_KNIFE_IT_URL` (including `/organizations/<org>`), `MW_KNIFE_IT_CLIENT`
//! and `MW_KNIFE_IT_KEY`; the test is skipped otherwise.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Cleanup {
    actions: Vec<Vec<String>>,
}

impl Cleanup {
    fn new() -> Self {
        Self {
            actions: Vec::new(),
        }
    }

    fn add(&mut self, action: Vec<String>) {
        self.actions.push(action);
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        while let Some(action) = self.actions.pop() {
            let _ = run(&action);
        }
    }
}

fn run(args: &[String]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mwc"))
        .env_remove("KNIFE_HOME")
        .env_remove("CHEF_PROFILE")
        .env_remove("CHEF_CREDENTIALS_FILE")
        .args(args)
        .output()
        .expect("could not run mwc")
}

fn mwc(args: &[&str]) -> Output {
    let mut full = Vec::new();
    if let (Ok(url), Ok(client), Ok(key)) = (
        std::env::var("MW_KNIFE_IT_URL"),
        std::env::var("MW_KNIFE_IT_CLIENT"),
        std::env::var("MW_KNIFE_IT_KEY"),
    ) {
        full.extend([
            "-s".to_string(),
            url,
            "-u".to_string(),
            client,
            "-k".to_string(),
            key,
        ]);
    }
    full.extend(args.iter().map(std::string::ToString::to_string));
    run(&full)
}

fn expect_success(output: Output, what: &str) -> String {
    let Output {
        status,
        stdout,
        stderr,
    } = output;
    assert!(
        status.success(),
        "{what} failed: {}\n{}",
        String::from_utf8_lossy(&stderr),
        String::from_utf8_lossy(&stdout)
    );
    String::from_utf8_lossy(&stdout).into_owned()
}

fn write_json(dir: &Path, name: &str, value: &serde_json::Value) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
    path
}

#[expect(
    clippy::too_many_lines,
    reason = "one end-to-end live workflow: node, role, environment, data bag, search and raw"
)]
#[test]
fn live_workflow() {
    if std::env::var("MW_KNIFE_IT_URL").is_err()
        || std::env::var("MW_KNIFE_IT_CLIENT").is_err()
        || std::env::var("MW_KNIFE_IT_KEY").is_err()
    {
        println!("skipping: MW_KNIFE_IT_URL, MW_KNIFE_IT_CLIENT or MW_KNIFE_IT_KEY not set");
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_current_dir(&home).unwrap();
    let suffix = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    );
    let mut cleanup = Cleanup::new();

    // Node lifecycle.
    let node = format!("mwc-it-node-{suffix}");
    let node_file = write_json(
        dir.path(),
        "node.json",
        &serde_json::json!({"name": node, "run_list": [], "chef_environment": "_default"}),
    );
    cleanup.add(vec![
        "-y".into(),
        "node".into(),
        "delete".into(),
        node.clone(),
    ]);
    expect_success(
        mwc(&["node", "from", "file", node_file.to_str().unwrap()]),
        "node from file",
    );
    expect_success(
        mwc(&["node", "run_list", "add", &node, "role[missing]"]),
        "node run_list add",
    );
    expect_success(mwc(&["tag", "create", &node, "live"]), "tag create");
    let tags = expect_success(mwc(&["tag", "list", &node]), "tag list");
    assert!(tags.contains("live"));

    // Role lifecycle.
    let role = format!("mwc_it_role_{suffix}");
    let role_file = write_json(
        dir.path(),
        "role.json",
        &serde_json::json!({"name": role, "run_list": [], "default_attributes": {}, "override_attributes": {}}),
    );
    cleanup.add(vec!["-y".into(), "role".into(), "delete".into(), role]);
    expect_success(
        mwc(&["role", "from", "file", role_file.to_str().unwrap()]),
        "role from file",
    );

    // Environment lifecycle.
    let environment = format!("mwc_it_env_{suffix}");
    let environment_file = write_json(
        dir.path(),
        "environment.json",
        &serde_json::json!({
            "name": environment,
            "cookbook_versions": {},
            "default_attributes": {},
            "override_attributes": {}
        }),
    );
    cleanup.add(vec![
        "-y".into(),
        "environment".into(),
        "delete".into(),
        environment,
    ]);
    expect_success(
        mwc(&[
            "environment",
            "from",
            "file",
            environment_file.to_str().unwrap(),
        ]),
        "environment from file",
    );

    // Data bag lifecycle.
    let bag = format!("mwc_it_bag_{suffix}");
    expect_success(mwc(&["data", "bag", "create", &bag]), "data bag create");
    let item_file = write_json(
        dir.path(),
        "item.json",
        &serde_json::json!({"id": "item1", "value": "x"}),
    );
    cleanup.add(vec![
        "-y".into(),
        "data".into(),
        "bag".into(),
        "delete".into(),
        bag.clone(),
    ]);
    expect_success(
        mwc(&[
            "data",
            "bag",
            "from",
            "file",
            &bag,
            item_file.to_str().unwrap(),
        ]),
        "data bag from file",
    );

    // Client lifecycle.
    let client = format!("mwc-it-client-{suffix}");
    let client_key = dir.path().join("client.pem");
    cleanup.add(vec![
        "-y".into(),
        "client".into(),
        "delete".into(),
        client.clone(),
    ]);
    expect_success(
        mwc(&[
            "client",
            "create",
            &client,
            "-d",
            "-f",
            client_key.to_str().unwrap(),
        ]),
        "client create",
    );

    // Cookbook upload, show, download, delete.
    let cookbook_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/cookbook");
    expect_success(
        mwc(&[
            "cookbook",
            "upload",
            "live_fixture",
            "-o",
            cookbook_root.to_str().unwrap(),
        ]),
        "cookbook upload",
    );
    cleanup.add(vec![
        "-y".into(),
        "cookbook".into(),
        "delete".into(),
        "live_fixture".into(),
        "1.0.0".into(),
    ]);
    let download = dir.path().join("download");
    expect_success(
        mwc(&[
            "cookbook",
            "download",
            "live_fixture",
            "1.0.0",
            "-D",
            download.to_str().unwrap(),
        ]),
        "cookbook download",
    );
    let downloaded = download.join("live_fixture-1.0.0/recipes/default.rb");
    assert_eq!(
        std::fs::read_to_string(&downloaded).unwrap(),
        std::fs::read_to_string(cookbook_root.join("live_fixture/recipes/default.rb")).unwrap()
    );

    // Search and raw.
    let search = expect_success(
        mwc(&["search", "node", &format!("name:{node}"), "-i"]),
        "search",
    );
    assert!(search.contains(&node));
    let org_url = std::env::var("MW_KNIFE_IT_URL").unwrap();
    let root = org_url
        .split_once("/organizations/")
        .map_or(org_url.as_str(), |(root, _)| root);
    let status = run(&[
        "-s".into(),
        root.into(),
        "-u".into(),
        std::env::var("MW_KNIFE_IT_CLIENT").unwrap(),
        "-k".into(),
        std::env::var("MW_KNIFE_IT_KEY").unwrap(),
        "raw".into(),
        "/_status".into(),
    ]);
    expect_success(status, "raw /_status");

    // Nodes, roles and environments are deleted by the cleanup guard.
    assert!(node_file.exists());
}
