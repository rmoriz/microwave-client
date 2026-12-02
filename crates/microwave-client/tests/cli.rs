use assert_cmd::Command;
use predicates::prelude::*;

fn mwk() -> Command {
    Command::cargo_bin("mwk").unwrap()
}

#[test]
fn no_arguments_is_an_error_exit_1() {
    mwk()
        .assert()
        .code(1)
        .stderr(predicate::str::contains("You need to pass a sub-command"));
}

#[test]
fn unknown_subcommand_exits_1() {
    mwk()
        .arg("does-not-exist")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("ERROR"));
}

#[test]
fn help_and_version_exit_0() {
    mwk().arg("--help").assert().code(0);
    mwk()
        .arg("--version")
        .assert()
        .code(0)
        .stdout(predicate::str::contains("mwk 0.1.0"));
    mwk()
        .arg("version")
        .assert()
        .code(0)
        .stdout(predicate::str::contains("knife-compatible 19.0.153"));
}

#[test]
fn invalid_format_exits_1_not_2() {
    mwk().args(["--format", "xml", "version"]).assert().code(1);
}
