#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use assert_cmd::Command;
use predicates::prelude::*;

fn mwc() -> Command {
    Command::cargo_bin("mwc").unwrap()
}

#[test]
fn no_arguments_is_an_error_exit_1() {
    mwc()
        .assert()
        .code(1)
        .stderr(predicate::str::contains("You need to pass a sub-command"));
}

#[test]
fn unknown_subcommand_exits_1() {
    mwc()
        .arg("does-not-exist")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("ERROR"));
}

#[test]
fn help_and_version_exit_0() {
    mwc().arg("--help").assert().code(0);
    mwc()
        .arg("--version")
        .assert()
        .code(0)
        // Release builds may append `git describe` metadata after the version.
        .stdout(predicate::str::starts_with("mwc 0.1.0"));
    mwc()
        .arg("version")
        .assert()
        .code(0)
        .stdout(predicate::str::contains("knife-compatible 19.0.153"));
}

#[test]
fn completions_print_to_stdout_without_a_configuration() {
    // An explicit config file that does not exist proves the command is
    // dispatched before configuration resolution.
    mwc()
        .args([
            "-c",
            "/nonexistent/mwc/completions.rb",
            "completions",
            "bash",
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("complete -F _mwc"));
}

#[test]
fn completions_write_the_shell_file_into_the_output_directory() {
    let directory = tempfile::tempdir().unwrap();
    mwc()
        .args(["completions", "zsh", "--output"])
        .arg(directory.path())
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Wrote"));
    let script = std::fs::read_to_string(directory.path().join("_mwc")).unwrap();
    assert!(script.starts_with("#compdef mwc"), "{script}");
}

#[test]
fn an_unknown_completion_shell_is_a_usage_error() {
    mwc()
        .args(["completions", "tcsh"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("tcsh"));
}

#[test]
fn invalid_format_exits_1_not_2() {
    mwc().args(["--format", "xml", "version"]).assert().code(1);
}
