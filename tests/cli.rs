//! Command-line surface: parsing, help, exit codes, text output.
mod common;

use common::Repo;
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
fn text_mode_track_untrack_messages() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    r.branch("feat-b", 1);
    let (code, out, _) = r.text(&["track", "feat-a", "--parent", "main"]);
    assert_eq!(code, 0);
    assert!(
        out.starts_with("tracked `feat-a` on top of `main` (base "),
        "{out}"
    );
    let (_, out, _) = r.text(&["track", "feat-b", "--parent", "feat-a"]);
    assert!(
        out.starts_with("tracked `feat-b` on top of `feat-a`"),
        "{out}"
    );
    let (_, out, _) = r.text(&["track", "feat-b", "--parent", "feat-a"]);
    assert!(out.starts_with("unchanged `feat-b`"), "{out}");
    let (_, out, _) = r.text(&["track", "feat-b", "--parent", "main"]);
    assert!(
        out.starts_with("updated `feat-b`") && out.contains("needs a restack"),
        "{out}"
    );
    let (code, out, _) = r.text(&["untrack", "feat-b"]);
    assert_eq!((code, out.trim()), (0, "untracked `feat-b`"));
}

#[test]
fn text_mode_empty_ls_suggests_track() {
    let r = Repo::new();
    let (code, out, _) = r.text(&["ls"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("main\n"), "{out}");
    assert!(out.contains("no tracked branches"), "{out}");
}

#[test]
fn text_mode_restack_reports_and_up_to_date() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    r.branch("feat-b", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    let (code, out, _) = r.text(&["restack"]);
    assert_eq!(code, 0);
    assert!(out.contains("nothing to restack"), "{out}");
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("a2");
    r.git(&["switch", "-q", "feat-b"]);
    let (code, out, _) = r.text(&["restack"]);
    assert_eq!(code, 0);
    assert!(out.contains("rewritten: feat-b"), "{out}");
    assert!(
        out.contains("push with: git push --force-with-lease origin feat-b"),
        "{out}"
    );
}

#[test]
fn text_mode_conflict_exits_two_and_continue_abort_messages() {
    let r = Repo::new();
    r.write_commit("f", "base\n", "add f");
    r.branch("feat-a", 0);
    r.write_commit("f", "a\n", "a changes f");
    r.branch("feat-b", 0);
    r.write_commit("f", "b\n", "b changes f");
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.git(&["switch", "-q", "feat-a"]);
    std::fs::write(r.path().join("f"), "a2\n").unwrap();
    r.git(&["commit", "-q", "-a", "--amend", "-m", "a again"]);
    r.git(&["switch", "-q", "feat-b"]);

    let (code, out, _) = r.text(&["restack"]);
    assert_eq!(code, 2);
    assert!(
        out.contains("conflict while rebasing `feat-b` onto `feat-a`"),
        "{out}"
    );
    assert!(out.contains("b changes f"), "{out}");
    assert!(out.contains("files:\n  f"), "{out}");
    assert!(out.contains("gsmr continue"), "{out}");

    let (code, out, _) = r.text(&["abort"]);
    assert_eq!(code, 0);
    assert!(
        out.contains("aborted restack: rebase of `feat-b` cancelled"),
        "{out}"
    );
    assert_eq!(r.text(&["abort"]).0, 1);
}

#[test]
fn continue_and_abort_without_operation() {
    let r = Repo::new();
    assert_eq!(r.gsmr_err(&["continue"]), "no_operation");
    assert_eq!(r.gsmr_err(&["abort"]), "no_operation");
}
