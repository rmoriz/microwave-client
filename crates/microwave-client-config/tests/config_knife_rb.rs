use std::path::Path;

use microwave_client_config::knife_rb::{apply, eval_str};
use microwave_client_config::{Config, SslVerifyMode};

const E2E: &str = r##"
current_dir = File.dirname(__FILE__)
log_level :info
log_location STDOUT
node_name "pivotal"
client_key "#{current_dir}/pivotal.pem"
chef_server_url "http://127.0.0.1:8000/organizations/e2e"
cookbook_path ["#{current_dir}/../cookbooks", "/srv/cookbooks"]
ssl_verify_mode :verify_none
knife[:editor] = "vim"
chef_repo_path "/root/work"
"##;

#[test]
fn accepts_the_e2e_config_and_interpolates_locals() {
    let map = eval_str(E2E, Path::new("/tmp/knife.rb")).unwrap();

    assert_eq!(map["log_level"], "info");
    assert_eq!(map["log_location"], "STDOUT");
    assert_eq!(map["node_name"], "pivotal");
    assert_eq!(map["client_key"], "/tmp/pivotal.pem");
    assert_eq!(
        map["chef_server_url"],
        "http://127.0.0.1:8000/organizations/e2e"
    );
    assert_eq!(map["cookbook_path"][0], "/tmp/../cookbooks");
    assert_eq!(map["cookbook_path"][1], "/srv/cookbooks");
    assert_eq!(map["ssl_verify_mode"], "verify_none");
    assert_eq!(map["knife.editor"], "vim");
    assert_eq!(map["chef_repo_path"], "/root/work");
}

#[test]
fn supports_literals_env_file_helpers_and_hashes() {
    let source = r#"
lit_single 'single'
lit_double "double"
lit_percent_q %q{percent q}
lit_percent_q_upper %Q(percent Q)
lit_words %w[one two]
from_env ENV["MWC_TEST_ENV"]
joined File.join("a", "b")
expanded File.expand_path("x", "/base")
dirname File.dirname("/tmp/knife.rb")
number 42
boolean true
nothing nil
hash { "a" => 1, b: "two" }
"#;
    std::env::set_var("MWC_TEST_ENV", "env-value");
    let map = eval_str(source, Path::new("/tmp/knife.rb")).unwrap();

    assert_eq!(map["lit_single"], "single");
    assert_eq!(map["lit_double"], "double");
    assert_eq!(map["lit_percent_q"], "percent q");
    assert_eq!(map["lit_percent_q_upper"], "percent Q");
    assert_eq!(map["lit_words"], serde_json::json!(["one", "two"]));
    assert_eq!(map["from_env"], "env-value");
    assert_eq!(map["joined"], "a/b");
    assert_eq!(map["expanded"], "/base/x");
    assert_eq!(map["dirname"], "/tmp");
    assert_eq!(map["number"], 42);
    assert_eq!(map["boolean"], true);
    assert!(map["nothing"].is_null());
    assert_eq!(map["hash"], serde_json::json!({"a": 1, "b": "two"}));
}

#[test]
fn multi_line_arrays_are_supported() {
    let map = eval_str(
        "cookbook_path [\n  \"/one\",\n  \"/two\",\n]\n",
        Path::new("/tmp/knife.rb"),
    )
    .unwrap();
    assert_eq!(map["cookbook_path"], serde_json::json!(["/one", "/two"]));
}

#[test]
fn rejects_unsupported_ruby_with_file_and_line() {
    for source in [
        "require \"json\"\n",
        "if true\nend\n",
        "x = <<~EOF\nbody\nEOF\n",
        "x = 1 + 2\n",
        "x = ENV[\"HOME\"].upcase\n",
        "raise \"nope\"\n",
        "puts \"nope\"\n",
    ] {
        let error = eval_str(source, Path::new("/tmp/knife.rb")).unwrap_err();
        assert!(
            error.to_string().contains("/tmp/knife.rb:1"),
            "source {source:?} -> {error}"
        );
    }
}

#[test]
fn reports_the_failing_line() {
    let error = eval_str(
        "node_name \"x\"\nrequire \"json\"\n",
        Path::new("/tmp/knife.rb"),
    )
    .unwrap_err();
    assert!(error.to_string().contains("/tmp/knife.rb:2"), "{error}");
}

#[test]
fn unknown_plain_assignments_are_stored() {
    let map = eval_str(
        "chef_repo_path \"/root/work\"\nclient_d_dir \"/etc/chef/client.d\"\n",
        Path::new("/tmp/knife.rb"),
    )
    .unwrap();
    assert_eq!(map["chef_repo_path"], "/root/work");
    assert_eq!(map["client_d_dir"], "/etc/chef/client.d");
}

#[test]
fn applies_typed_keys_and_resolves_key_paths_against_the_base_directory() {
    let map = eval_str(
        "node_name \"alice\"\nclient_key \"keys/alice.pem\"\nssl_verify_mode :verify_none\nverify_api_cert false\nknife[:editor] = \"vim\"\n",
        Path::new("/repo/.chef/knife.rb"),
    )
    .unwrap();
    let mut config = Config::default();
    apply(&map, Path::new("/repo/.chef"), &mut config).unwrap();

    assert_eq!(config.node_name.as_deref(), Some("alice"));
    assert_eq!(
        config.client_key.as_deref(),
        Some(Path::new("/repo/.chef/keys/alice.pem"))
    );
    assert_eq!(config.ssl_verify_mode, SslVerifyMode::VerifyNone);
    assert!(!config.verify_api_cert);
    assert_eq!(
        config.knife.get("editor").and_then(|value| value.as_str()),
        Some("vim")
    );
}

#[test]
fn knife_bastion_activation_is_a_noop() {
    for source in [
        "require \"knife-bastion/activate\"\nnode_name \"x\"\n",
        "require 'knife-bastion/activate'\nnode_name \"x\"\n",
        "require 'knife-bastion'\nnode_name \"x\"\n",
    ] {
        let map = eval_str(source, Path::new("/tmp/knife.rb")).unwrap();
        assert_eq!(map["node_name"], "x", "{source}");
    }

    let error = eval_str("require \"json\"\n", Path::new("/tmp/knife.rb")).unwrap_err();
    assert!(error.to_string().contains(":1:"), "{error}");
}
