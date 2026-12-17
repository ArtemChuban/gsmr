mod common;

use common::Repo;

fn mr(iid: u32, source: &str, target: &str, extra: &str) -> String {
    format!(
        r#"{{"iid":{iid},"state":"opened","source_branch":"{source}","target_branch":"{target}",
        "draft":false,"detailed_merge_status":"mergeable","head_pipeline":{{"status":"success"}}{extra}}}"#
    )
}

fn stack() -> Repo {
    let r = Repo::new().with_glab();
    r.branch("feat-a", 1);
    r.branch("feat-b", 1);
    r
}

#[test]
fn track_without_parent_uses_mr_target() {
    let r = stack();
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.fake_mr_list("feat-b", &format!("[{}]", mr(102, "feat-b", "feat-a", "")));
    let v = r.gsmr_ok(&["track", "feat-b"]);
    assert_eq!(v["parent"], "feat-a");
    assert_eq!(v["mr"], 102);
    assert_eq!(v["base"], r.rev("feat-a"));
    let ls = r.gsmr_ok(&["ls"]);
    assert_eq!(ls["tree"][0]["children"][0]["mr"], 102);
}

#[test]
fn track_without_parent_and_without_mr_needs_parent() {
    let r = stack();
    assert_eq!(r.gsmr_err(&["track", "feat-b"]), "parent_required");
}

#[test]
fn track_without_parent_target_not_tracked() {
    let r = stack();
    r.fake_mr_list("feat-b", &format!("[{}]", mr(102, "feat-b", "feat-a", "")));
    assert_eq!(r.gsmr_err(&["track", "feat-b"]), "parent_not_tracked");
}

#[test]
fn track_with_parent_does_not_call_glab() {
    let r = stack();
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

#[test]
fn ls_remote_shows_mr_state_and_target_mismatch() {
    let r = stack();
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    // feat-a: found by source branch (not cached yet); feat-b: draft, targets main (wrong)
    r.fake_mr_list("feat-a", &format!("[{}]", mr(101, "feat-a", "main", "")));
    r.fake_mr_view(101, &mr(101, "feat-a", "main", ""));
    r.fake_mr_list("feat-b", &format!("[{}]", mr(102, "feat-b", "main", "")));
    r.fake_mr_view(
        102,
        r#"{"iid":102,"state":"opened","draft":true,"target_branch":"main",
        "detailed_merge_status":"ci_still_running","head_pipeline":{"status":"running"}}"#,
    );
    let v = r.gsmr_ok(&["ls", "--remote"]);
    let a = &v["tree"][0];
    assert_eq!(a["mr"], 101);
    assert_eq!(a["remote"]["state"], "opened");
    assert_eq!(a["remote"]["merge_status"], "mergeable");
    assert_eq!(a["remote"]["pipeline"], "success");
    assert_eq!(a["remote"]["target_mismatch"], false);
    let b = &a["children"][0];
    assert_eq!(b["mr"], 102);
    assert_eq!(b["remote"]["draft"], true);
    assert_eq!(b["remote"]["pipeline"], "running");
    assert_eq!(b["remote"]["target_mismatch"], true);

    // numbers are cached: the second run views by IID without listing
    let before = r.glab_calls().len();
    r.gsmr_ok(&["ls", "--remote"]);
    let calls = r.glab_calls();
    assert!(
        calls[before..].iter().all(|c| c.starts_with("mr view")),
        "{calls:?}"
    );
}

#[test]
fn ls_remote_branch_without_mr_has_no_remote() {
    let r = stack();
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    let v = r.gsmr_ok(&["ls", "--remote"]);
    assert!(v["tree"][0].get("remote").is_none());
    assert!(v["tree"][0].get("mr").is_none());
}

#[test]
fn ls_without_remote_never_calls_glab() {
    let r = stack();
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["ls"]);
    assert!(r.glab_calls().is_empty());
}

#[test]
fn all_has_short_flag() {
    let r = stack();
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    assert_eq!(r.gsmr_ok(&["ls", "-a"]), r.gsmr_ok(&["ls", "--all"]));
    r.gsmr_ok(&["restack", "-a"]);
}
