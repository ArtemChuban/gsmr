//! `gsmr track`: parent/base resolution and validation.

use crate::common::Repo;
use crate::fixtures::{chain, glab_stack, mr_full};
use serde_json::Value;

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
fn track_trunk_is_refused() {
    let r = Repo::new();
    assert_eq!(
        r.gsmr_err(&["track", "main", "--parent", "main"]),
        "is_trunk"
    );
}

#[test]
fn track_unknown_parent_branch_is_not_tracked() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    assert_eq!(
        r.gsmr_err(&["track", "feat-a", "--parent", "ghost"]),
        "parent_not_tracked"
    );
}

#[test]
fn track_self_as_parent_is_a_cycle() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    assert_eq!(
        r.gsmr_err(&["track", "feat-a", "--parent", "feat-a"]),
        "cycle"
    );
}

#[test]
fn track_with_explicit_base_must_be_an_ancestor() {
    let r = Repo::new();
    let main_sha = r.rev("main");
    r.branch("feat-a", 2);
    r.git(&["switch", "-q", "main"]);
    r.branch("other", 1);
    let other = r.rev("other");
    assert_eq!(
        r.gsmr_err(&["track", "feat-a", "--parent", "main", "--base", &other]),
        "invalid_base"
    );
    assert_eq!(
        r.gsmr_err(&[
            "track",
            "feat-a",
            "--parent",
            "main",
            "--base",
            "no-such-rev"
        ]),
        "invalid_base"
    );
    let v = r.gsmr_ok(&[
        "track",
        "feat-a",
        "--parent",
        "main",
        "--base",
        &main_sha[..8],
    ]);
    assert_eq!(v["base"], main_sha);
    assert_eq!(v["needs_restack"], false);
}

#[test]
fn track_missing_branch() {
    let r = Repo::new();
    assert_eq!(
        r.gsmr_err(&["track", "nope", "--parent", "main"]),
        "branch_not_found"
    );
}

#[test]
fn track_reports_needs_restack_when_parent_moved() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    r.git(&["switch", "-q", "main"]);
    r.commit("main moves");
    let v = r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    // fork point of feat-a is the old main, main moved on
    assert_eq!(v["needs_restack"], true);
    assert_eq!(v["status"], "tracked");
}

#[test]
fn retrack_keeps_mr_number() {
    let r = Repo::new().with_glab();
    r.branch("feat-a", 1);
    r.fake_mr_list(
        "feat-a",
        r#"[{"iid":42,"state":"opened","source_branch":"feat-a","target_branch":"main"}]"#,
    );
    let v = r.gsmr_ok(&["track", "feat-a"]);
    assert_eq!(v["mr"], 42);
    // re-track with an explicit parent: mr stays
    let v = r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    assert_eq!(v["mr"], 42);
    assert_eq!(v["status"], "unchanged");
    // re-track without args keeps the parent
    let v = r.gsmr_ok(&["track", "feat-a"]);
    assert_eq!(v["parent"], "main");
    assert_eq!(r.state_json()["branches"]["feat-a"]["mr"], 42);
}

#[test]
fn track_mr_with_empty_target_needs_parent() {
    let r = Repo::new().with_glab();
    r.branch("feat-a", 1);
    r.fake_mr_list("feat-a", r#"[{"iid":3,"source_branch":"feat-a"}]"#);
    assert_eq!(r.gsmr_err(&["track", "feat-a"]), "parent_required");
}

#[test]
fn track_ignores_mr_of_another_source_branch() {
    let r = Repo::new().with_glab();
    r.branch("feat-a", 1);
    r.fake_mr_list(
        "feat-a",
        r#"[{"iid":3,"source_branch":"different","target_branch":"main"}]"#,
    );
    assert_eq!(r.gsmr_err(&["track", "feat-a"]), "parent_required");
}

#[test]
fn track_invalid_glab_json_is_glab_failed() {
    let r = Repo::new().with_glab();
    r.branch("feat-a", 1);
    r.fake_mr_list("feat-a", "this is not json");
    assert_eq!(r.gsmr_err(&["track", "feat-a"]), "glab_failed");
}

#[test]
fn track_empty_glab_output_means_no_mr() {
    let r = Repo::new().with_glab();
    r.branch("feat-a", 1);
    r.fake_mr_list("feat-a", "");
    assert_eq!(r.gsmr_err(&["track", "feat-a"]), "parent_required");
}

#[test]
fn track_in_a_repo_with_master_trunk() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let o = std::process::Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(o.status.success(), "{args:?}");
    };
    run(&["init", "-q", "-b", "master"]);
    run(&["commit", "-q", "--allow-empty", "-m", "i"]);
    run(&["switch", "-q", "-c", "feat"]);
    run(&["commit", "-q", "--allow-empty", "-m", "f"]);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .args(["track", "feat", "--parent", "master", "--json"])
        .current_dir(dir.path())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    let st: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join(".git/gsmr/state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(st["trunk"], "master");
    assert_eq!(st["remote"], "origin");
    assert_eq!(st["version"], 1);
}

#[test]
fn unknown_trunk_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let g = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap()
    };
    g(&["init", "-q", "-b", "develop"]);
    g(&["commit", "-q", "--allow-empty", "-m", "i"]);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .args(["ls", "--json"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"]["code"], "trunk_unknown");
    assert!(v["error"]["hint"].as_str().unwrap().contains("origin/HEAD"));
}

#[test]
fn track_computes_base_and_log_shows_tree() {
    let r = chain();
    let v = r.gsmr_ok(&["ls"]);
    assert_eq!(v["trunk"], "main");
    assert_eq!(v["current"], "feat-b");
    let a = &v["tree"][0];
    assert_eq!(a["name"], "feat-a");
    assert_eq!(a["base"], r.rev("main"));
    assert_eq!(a["commits"], 2);
    assert_eq!(a["status"], "ok");
    let b = &a["children"][0];
    assert_eq!(b["name"], "feat-b");
    assert_eq!(b["base"], r.rev("feat-a"));
    assert_eq!(b["commits"], 1);
    assert_eq!(b["current"], true);
}

#[test]
fn needs_restack_after_parent_rewritten() {
    let r = chain();
    r.git(&["switch", "-q", "feat-a"]);
    r.git(&["commit", "-q", "--amend", "--allow-empty", "-m", "amended"]);
    let v = r.gsmr_ok(&["ls"]);
    assert_eq!(v["tree"][0]["status"], "ok");
    assert_eq!(v["tree"][0]["children"][0]["status"], "needs-restack");
}

#[test]
fn track_requires_parent_and_tracked_parent() {
    let r = Repo::new().with_glab();
    r.branch("feat-a", 1);
    r.branch("feat-b", 1);
    assert_eq!(r.gsmr_err(&["track", "feat-b"]), "parent_required");
    assert_eq!(
        r.gsmr_err(&["track", "feat-b", "--parent", "feat-a"]),
        "parent_not_tracked"
    );
    assert_eq!(
        r.gsmr_err(&["track", "nope", "--parent", "main"]),
        "branch_not_found"
    );
    assert_eq!(
        r.gsmr_err(&["track", "main", "--parent", "main"]),
        "is_trunk"
    );
}

#[test]
fn track_explicit_base() {
    let r = Repo::new();
    r.branch("feat-a", 3);
    let mid = r.rev("feat-a~1");
    let v = r.gsmr_ok(&["track", "feat-a", "--parent", "main", "--base", &mid]);
    assert_eq!(v["base"], mid);
    assert_eq!(v["needs_restack"], true);
    assert_eq!(r.gsmr_ok(&["ls"])["tree"][0]["commits"], 1);
    assert_eq!(
        r.gsmr_err(&["track", "feat-a", "--base", "feat-a~5"]),
        "invalid_base"
    );
}

#[test]
fn reparent_keeps_base_and_marks_needs_restack() {
    let r = chain();
    let b_base = r.rev("feat-a");
    let v = r.gsmr_ok(&["track", "feat-b", "--parent", "main"]);
    assert_eq!(v["status"], "updated");
    assert_eq!(v["base"], b_base);
    assert_eq!(v["needs_restack"], true);
    let log = r.gsmr_ok(&["ls", "--all"]);
    let names: Vec<_> = log["tree"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["name"].clone())
        .collect();
    assert_eq!(names, ["feat-a", "feat-b"]);
    assert_eq!(log["tree"][1]["status"], "needs-restack");
}

#[test]
fn cycle_is_rejected() {
    let r = chain();
    assert_eq!(
        r.gsmr_err(&["track", "feat-a", "--parent", "feat-b"]),
        "cycle"
    );
    assert_eq!(
        r.gsmr_err(&["track", "feat-a", "--parent", "feat-a"]),
        "cycle"
    );
}

#[test]
fn track_and_untrack_work_on_dirty_tree_but_not_during_operation() {
    let r = chain();
    std::fs::write(r.path().join("f"), "x").unwrap();
    r.git(&["add", "f"]);
    r.gsmr_ok(&["untrack", "feat-b"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.git(&["reset", "-q", "--hard"]);
    std::fs::write(
        r.path().join(".git/gsmr/op.json"),
        r#"{"operation":"restack"}"#,
    )
    .unwrap();
    assert_eq!(r.gsmr_err(&["untrack", "feat-b"]), "operation_in_progress");
    r.gsmr_ok(&["ls"]); // read-only commands still work
}

#[test]
fn track_without_parent_uses_mr_target() {
    let r = glab_stack();
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.fake_mr_list(
        "feat-b",
        &format!("[{}]", mr_full(102, "feat-b", "feat-a", "")),
    );
    let v = r.gsmr_ok(&["track", "feat-b"]);
    assert_eq!(v["parent"], "feat-a");
    assert_eq!(v["mr"], 102);
    assert_eq!(v["base"], r.rev("feat-a"));
    let ls = r.gsmr_ok(&["ls"]);
    assert_eq!(ls["tree"][0]["children"][0]["mr"], 102);
}

#[test]
fn track_without_parent_and_without_mr_needs_parent() {
    let r = glab_stack();
    assert_eq!(r.gsmr_err(&["track", "feat-b"]), "parent_required");
}

#[test]
fn track_without_parent_target_not_tracked() {
    let r = glab_stack();
    r.fake_mr_list(
        "feat-b",
        &format!("[{}]", mr_full(102, "feat-b", "feat-a", "")),
    );
    assert_eq!(r.gsmr_err(&["track", "feat-b"]), "parent_not_tracked");
}

#[test]
fn track_with_parent_does_not_call_glab() {
    let r = glab_stack();
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    assert!(r.glab_calls().is_empty());
}

#[test]
fn glab_missing_is_glab_failed() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .args(["track", "feat-a", "--json"])
        .current_dir(r.path())
        .env("GSMR_GLAB", "/nonexistent/glab")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"]["code"], "glab_failed");
}
