use microwave_client_ssh::{manual_hosts, select_hosts, ssh_argv, Host, SshSettings};
use serde_json::json;

fn settings() -> SshSettings {
    SshSettings {
        user: Some("alice".into()),
        identity_file: Some("/keys/id".into()),
        port: None,
        gateway: Some("bastion".into()),
        forward_agent: true,
        host_key_verify: true,
        timeout: 120,
        pty: false,
        concurrency: 10,
        exit_on_error: false,
    }
}

fn host() -> Host {
    Host {
        target: "web1".into(),
        port: None,
        prefix: "web1".into(),
    }
}

#[test]
fn explicit_attribute_is_strict_and_never_falls_back() {
    let rows = vec![
        json!({"url": "http://chef/nodes/a", "data": {"target": "100.64.0.1", "fqdn": "a.example"}}),
        json!({"url": "http://chef/nodes/b", "data": {"fqdn": "b.example"}}),
    ];
    let selection = select_hosts(&rows, Some("wt0"), None);
    assert_eq!(selection.hosts.len(), 1);
    assert_eq!(selection.hosts[0].target, "100.64.0.1");
    assert_eq!(selection.skipped, 1);
}

#[test]
fn default_target_prefers_cloud_hostname_then_fqdn() {
    let rows = vec![
        json!({"url": "http://chef/nodes/a", "data": {"cloud": {"public_hostname": "a.cloud"}, "fqdn": "a.example"}}),
        json!({"url": "http://chef/nodes/b", "data": {"fqdn": "b.example"}}),
    ];
    let selection = select_hosts(&rows, None, None);
    let targets: Vec<&str> = selection.hosts.iter().map(|h| h.target.as_str()).collect();
    assert_eq!(targets, vec!["a.cloud", "b.example"]);
}

#[test]
fn cloud_ssh_port_and_prefix_attribute_are_used() {
    let rows = vec![json!({
        "url": "http://chef/nodes/a",
        "data": {
            "fqdn": "a.example",
            "cloud": {"public_ssh_port": 2222},
            "prefix": "web"
        }
    })];
    let selection = select_hosts(&rows, None, Some("role_prefix"));
    assert_eq!(selection.hosts[0].port, Some(2222));
    assert_eq!(selection.hosts[0].prefix, "web");
}

#[test]
fn manual_list_splits_on_whitespace() {
    let hosts = manual_hosts(" web1 alice@web2.example ");
    assert_eq!(hosts.len(), 2);
    assert_eq!(hosts[1].target, "alice@web2.example");
}

#[test]
fn argv_uses_openssh_flags_and_omits_unconfigured_port() {
    assert_eq!(
        ssh_argv(&host(), &settings(), "hostname"),
        vec![
            "-T",
            "-A",
            "-i",
            "/keys/id",
            "-J",
            "bastion",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=120",
            "-o",
            "StrictHostKeyChecking=yes",
            "--",
            "alice@web1",
            "hostname",
        ]
    );
}

#[test]
fn pty_disables_t_and_host_key_verification_adds_no_known_hosts() {
    let mut settings = settings();
    settings.user = None;
    settings.identity_file = None;
    settings.gateway = None;
    settings.forward_agent = false;
    settings.pty = true;
    settings.host_key_verify = false;
    let argv = ssh_argv(&host(), &settings, "uptime");
    assert_eq!(argv[0], "-t");
    assert!(argv.contains(&"StrictHostKeyChecking=no".to_string()));
    assert!(argv.contains(&"UserKnownHostsFile=/dev/null".to_string()));
    assert!(argv.contains(&"web1".to_string()));
}

#[test]
fn the_configured_port_wins_over_the_node_port() {
    let mut settings = settings();
    settings.port = Some(2200);
    let mut host = host();
    host.port = Some(2222);
    let argv = ssh_argv(&host, &settings, "true");
    let index = argv.iter().position(|arg| arg == "-p").unwrap();
    assert_eq!(argv[index + 1], "2200");
}

#[test]
fn option_like_targets_and_manual_entries_are_rejected() {
    let rows = vec![json!({
        "data": {"target": "-oProxyCommand=echo PWNED", "fqdn": "x.example"}
    })];
    let selection = select_hosts(&rows, Some("wt0"), None);
    assert_eq!(selection.hosts, Vec::<microwave_client_ssh::Host>::new());
    assert_eq!(selection.skipped, 1);
    assert_eq!(
        manual_hosts("-oProxyCommand=id"),
        Vec::<microwave_client_ssh::Host>::new()
    );
}
