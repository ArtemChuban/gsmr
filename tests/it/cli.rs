//! Command-line surface: parsing, help, exit codes, error format.

use crate::common::Repo;
use std::process::Command;

fn bare(args: &[&str]) -> (i32, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .args(args)
        .current_dir(dir.path())
        .env("GIT_CEILING_DIRECTORIES", dir.path().parent().unwrap())
        .output()
        .unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn help_and_version_exit_zero_outside_a_repo() {
    let (code, out, _) = bare(&["--help"]);
    assert_eq!(code, 0);
    for cmd in [
        "track",
        "untrack",
        "ls",
        "restack",
        "sync",
        "continue",
        "abort",
        "completions",
    ] {
        assert!(out.contains(cmd), "help lacks {cmd}: {out}");
    }
    let (code, out, _) = bare(&["--version"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("gsmr "), "{out}");
}

#[test]
fn every_subcommand_has_help_with_examples_or_description() {
    for cmd in [
        "track",
        "untrack",
        "ls",
        "restack",
        "sync",
        "continue",
        "abort",
        "completions",
    ] {
        let (code, out, _) = bare(&[cmd, "--help"]);
        assert_eq!(code, 0, "{cmd}");
        assert!(out.contains("Usage:"), "{cmd}: {out}");
    }
    let (_, out, _) = bare(&["track", "--help"]);
    assert!(out.contains("--parent") && out.contains("--base") && out.contains("Examples:"));
    let (_, out, _) = bare(&["sync", "--help"]);
    assert!(out.contains("--all") && out.contains("-a"));
}

#[test]
fn usage_errors_exit_one_not_two() {
    // exit code 2 is reserved for "stopped, user action needed"
    let (code, _, err) = bare(&["bogus"]);
    assert_eq!(code, 1);
    assert!(err.contains("error"), "{err}");
    assert_eq!(bare(&[]).0, 1);
    assert_eq!(bare(&["track"]).0, 1); // missing branch
    assert_eq!(bare(&["ls", "--no-such-flag"]).0, 1);
    assert_eq!(bare(&["completions", "notashell"]).0, 1);
}

#[test]
fn completions_for_every_shell() {
    for sh in ["bash", "zsh", "fish", "elvish", "powershell"] {
        let (code, out, _) = bare(&["completions", sh]);
        assert_eq!(code, 0, "{sh}");
        assert!(out.contains("gsmr"), "{sh}: {out}");
        assert!(out.contains("COMPLETE"), "{sh}");
    }
}

#[test]
fn json_flag_works_before_and_after_the_subcommand() {
    let r = Repo::new();
    for args in [&["--json", "ls"][..], &["ls", "--json"][..]] {
        let (code, out, _) = r.text(args);
        assert_eq!(code, 0);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["ok"], true);
    }
}

#[test]
fn json_output_is_a_single_line_object() {
    let r = Repo::new();
    let (_, out, _) = r.text(&["ls", "--json"]);
    assert_eq!(out.trim_end().lines().count(), 1);
}

#[test]
fn errors_in_text_mode_go_to_stderr_with_hint() {
    let r = Repo::new();
    let (code, out, err) = r.text(&["untrack", "nope"]);
    assert_eq!(code, 1);
    assert!(out.is_empty(), "stdout must stay empty: {out}");
    assert!(err.contains("error: branch `nope` is not tracked"), "{err}");
    assert!(err.contains("hint: start tracking it"), "{err}");
}

#[test]
fn errors_in_json_mode_carry_code_message_hint() {
    let r = Repo::new();
    let (code, v) = r.gsmr(&["untrack", "nope"]);
    assert_eq!(code, 1);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "not_tracked");
    assert!(v["error"]["message"].as_str().unwrap().contains("nope"));
    assert!(
        v["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("gsmr track nope")
    );
}

#[test]
fn state_errors_have_no_hint_key() {
    let r = Repo::new();
    r.gsmr_ok(&["ls"]);
    std::fs::create_dir_all(r.path().join(".git/gsmr")).unwrap();
    std::fs::write(r.state_path(), "oops").unwrap();
    let (code, v) = r.gsmr(&["ls"]);
    assert_eq!(code, 1);
    assert_eq!(v["error"]["code"], "state_error");
    assert!(v["error"].get("hint").is_none());
}

#[test]
fn outside_repo_is_not_a_repo() {
    let dir = tempfile::tempdir().unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .args(["ls", "--json"])
        .current_dir(dir.path())
        .env("GIT_CEILING_DIRECTORIES", dir.path().parent().unwrap())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"]["code"], "not_a_repo");
}

#[test]
fn completions_work_outside_a_repo() {
    let dir = tempfile::tempdir().unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .args(["completions", "bash"])
        .current_dir(dir.path())
        .env("GIT_CEILING_DIRECTORIES", dir.path().parent().unwrap())
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("_clap_complete_gsmr") && s.contains("COMPLETE"),
        "{s}"
    );
}
