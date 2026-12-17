mod common;

use common::Repo;

/// main -> feat-a (2 commits) -> feat-b (1 commit), checked out on feat-b.
fn chain() -> Repo {
    let r = Repo::new();
    r.branch("feat-a", 2);
    r.branch("feat-b", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r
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
fn state_lives_in_common_dir() {
    let r = chain();
    assert!(r.path().join(".git/gsmr/state.json").exists());
    assert!(!r.path().join(".git/gsmr/state.lock").exists());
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
fn missing_branch_is_reported() {
    let r = chain();
    r.git(&["switch", "-q", "main"]);
    r.git(&["branch", "-D", "feat-b"]);
    let v = r.gsmr_ok(&["ls", "--all"]);
    assert_eq!(v["tree"][0]["children"][0]["status"], "missing");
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
fn untrack_refuses_with_children_then_works_bottom_up() {
    let r = chain();
    assert_eq!(r.gsmr_err(&["untrack", "feat-a"]), "has_children");
    r.gsmr_ok(&["untrack", "feat-b"]);
    r.gsmr_ok(&["untrack", "feat-a"]);
    assert_eq!(r.gsmr_err(&["untrack", "feat-a"]), "not_tracked");
    // git branches are untouched
    r.git(&["rev-parse", "--verify", "feat-a"]);
    assert_eq!(r.gsmr_ok(&["ls"])["tree"].as_array().unwrap().len(), 0);
}

#[test]
fn log_defaults_to_current_tree_and_all_shows_every_tree() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    r.git(&["switch", "-q", "main"]);
    r.branch("fix-x", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "fix-x", "--parent", "main"]);
    assert_eq!(r.gsmr_ok(&["ls"])["tree"].as_array().unwrap().len(), 1);
    assert_eq!(
        r.gsmr_ok(&["ls", "--all"])["tree"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    r.git(&["switch", "-q", "main"]);
    assert_eq!(r.gsmr_ok(&["ls"])["tree"].as_array().unwrap().len(), 2);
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
fn text_output_renders_tree() {
    let r = chain();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .arg("ls")
        .current_dir(r.path())
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("main\n└─ feat-a  2 commits\n   └─ feat-b  1 commit   ← current"),
        "{s}"
    );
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

fn complete(r: &Repo, words: &[&str]) -> Vec<String> {
    // protocol of clap_complete's bash registration: COMPLETE=bash, _CLAP_COMPLETE_INDEX, args after `--`
    let mut args = vec!["--".to_string(), "gsmr".to_string()];
    args.extend(words.iter().map(|w| w.to_string()));
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .args(&args)
        .current_dir(r.path())
        .env("COMPLETE", "bash")
        .env("_CLAP_COMPLETE_INDEX", words.len().to_string())
        .env("_CLAP_IFS", "\n")
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.starts_with('-'))
        .map(String::from)
        .collect()
}

#[test]
fn completes_branch_names() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    r.branch("feat-b", 1);
    r.branch("other", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    assert_eq!(complete(&r, &["track", "f"]), ["feat-a", "feat-b"]);
    assert_eq!(complete(&r, &["untrack", ""]), ["feat-a"]);
    assert_eq!(
        complete(&r, &["track", "feat-b", "--parent", ""]),
        ["main", "feat-a"]
    );
}
