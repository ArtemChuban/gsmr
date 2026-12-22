//! `gsmr ls`: tree rendering, scope, `--remote`.

use crate::common::Repo;
use crate::fixtures::{chain, glab_stack, mr_full, short_chain};
use serde_json::Value;

#[test]
fn text_mode_empty_ls_suggests_track() {
    let r = Repo::new();
    let (code, out, _) = r.text(&["ls"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("main\n"), "{out}");
    assert!(out.contains("no tracked branches"), "{out}");
}

#[test]
fn ls_json_shape() {
    let r = short_chain();
    let v = r.gsmr_ok(&["ls"]);
    assert_eq!(v["trunk"], "main");
    assert_eq!(v["current"], "feat-b");
    let a = &v["tree"][0];
    assert_eq!(a["name"], "feat-a");
    assert_eq!(a["status"], "ok");
    assert_eq!(a["commits"], 1);
    assert_eq!(a["current"], false);
    assert_eq!(a["parent"], "main");
    assert!(a.get("remote").is_none() && a.get("mr").is_none());
    assert_eq!(a["children"][0]["name"], "feat-b");
    assert_eq!(a["children"][0]["current"], true);
}

#[test]
fn ls_reports_missing_branch() {
    let r = chain();
    r.git(&["switch", "-q", "main"]);
    r.git(&["branch", "-q", "-D", "feat-b"]);
    let v = r.gsmr_ok(&["ls"]);
    assert_eq!(v["tree"][0]["children"][0]["status"], "missing");
    assert_eq!(v["tree"][0]["children"][0]["commits"], 0);
    let (_, out, _) = r.text(&["ls"]);
    assert!(out.contains("feat-b      missing"), "{out}");
}

#[test]
fn ls_on_detached_head_shows_everything() {
    let r = chain();
    r.git(&["switch", "-q", "--detach", "main"]);
    let v = r.gsmr_ok(&["ls"]);
    assert!(v["current"].is_null());
    assert_eq!(v["tree"].as_array().unwrap().len(), 1);
}

#[test]
fn ls_on_trunk_shows_all_trees() {
    let r = chain();
    r.git(&["switch", "-q", "main"]);
    r.branch("solo", 1);
    r.gsmr_ok(&["track", "solo", "--parent", "main"]);
    r.git(&["switch", "-q", "main"]);
    let v = r.gsmr_ok(&["ls"]);
    assert_eq!(v["tree"].as_array().unwrap().len(), 2);
}

#[test]
fn ls_marks_needs_restack_in_text() {
    let r = chain();
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("changed");
    let (_, out, _) = r.text(&["ls"]);
    assert!(out.contains("feat-b  +1  ↻"), "{out}");
    let v = r.gsmr_ok(&["ls"]);
    assert_eq!(v["tree"][0]["children"][0]["status"], "needs-restack");
    assert_eq!(v["tree"][0]["status"], "ok");
}

#[test]
fn ls_remote_without_glab_binary_fails() {
    let r = chain();
    let (code, out, _) = r.raw(
        &["ls", "--remote", "--json"],
        &[("GSMR_GLAB", "/nonexistent/glab")],
    );
    assert_eq!(code, 1);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["error"]["code"], "glab_failed");
}

#[test]
fn ls_remote_caches_mr_numbers_in_state() {
    let r = Repo::new().with_glab();
    r.branch("feat-a", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    let m = r#"{"iid":5,"state":"opened","source_branch":"feat-a","target_branch":"main"}"#;
    r.fake_mr_list("feat-a", &format!("[{m}]"));
    r.fake_mr_view(5, m);
    let v = r.gsmr_ok(&["ls", "--remote"]);
    assert_eq!(v["tree"][0]["mr"], 5);
    assert_eq!(r.state_json()["branches"]["feat-a"]["mr"], 5);
    // second run goes straight to `mr view`, no list
    let before = r.glab_calls().len();
    r.gsmr_ok(&["ls", "--remote"]);
    let new: Vec<_> = r.glab_calls().split_off(before);
    assert!(new.iter().all(|c| c.starts_with("mr view 5")), "{new:?}");
}

#[test]
fn ls_remote_skips_mr_cache_while_locked() {
    let r = Repo::new().with_glab();
    r.branch("feat-a", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    let m = r#"{"iid":5,"state":"opened","source_branch":"feat-a","target_branch":"main"}"#;
    r.fake_mr_list("feat-a", &format!("[{m}]"));
    r.fake_mr_view(5, m);
    let lock = r.path().join(".git/gsmr/state.lock");
    std::fs::write(&lock, "").unwrap();
    let v = r.gsmr_ok(&["ls", "--remote"]);
    assert_eq!(v["tree"][0]["mr"], 5);
    assert!(r.state_json()["branches"]["feat-a"].get("mr").is_none());
    assert!(
        lock.exists(),
        "a lock held by another process is left alone"
    );
}

#[test]
fn ls_remote_text_flags_draft_and_pipeline() {
    let r = Repo::new().with_glab();
    r.branch("feat-a", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    let m =
        r#"{"iid":5,"state":"opened","draft":true,"source_branch":"feat-a","target_branch":"main",
        "detailed_merge_status":"ci_still_running","head_pipeline":{"status":"running"}}"#
            .replace('\n', "");
    r.fake_mr_list("feat-a", &format!("[{m}]"));
    r.fake_mr_view(5, &m);
    let (code, out, _) = r.text(&["ls", "--remote"]);
    assert_eq!(code, 0);
    assert!(out.contains("!5"), "{out}");
    assert!(out.contains("●  draft"), "{out}");
    assert!(
        !out.contains("opened") && !out.contains("ci_still_running"),
        "{out}"
    );
    assert!(!out.contains('⚠'), "{out}");
}

#[test]
fn ls_remote_stale_cached_mr_is_glab_failed() {
    let r = Repo::new().with_glab();
    r.branch("feat-a", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    let mut st = r.state_json();
    st["branches"]["feat-a"]["mr"] = 99.into();
    std::fs::write(r.state_path(), st.to_string()).unwrap();
    assert_eq!(r.gsmr_err(&["ls", "--remote"]), "glab_failed");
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
fn text_output_renders_tree() {
    let r = chain();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .arg("ls")
        .current_dir(r.path())
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("main\n└─ feat-a     +2\n   └─ feat-b  +1  ← current"),
        "{s}"
    );
}

#[test]
fn ls_remote_shows_mr_state_and_target_mismatch() {
    let r = glab_stack();
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    // feat-a: found by source branch (not cached yet); feat-b: draft, targets main (wrong)
    r.fake_mr_list(
        "feat-a",
        &format!("[{}]", mr_full(101, "feat-a", "main", "")),
    );
    r.fake_mr_view(101, &mr_full(101, "feat-a", "main", ""));
    r.fake_mr_list(
        "feat-b",
        &format!("[{}]", mr_full(102, "feat-b", "main", "")),
    );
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
    let r = glab_stack();
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    let v = r.gsmr_ok(&["ls", "--remote"]);
    assert!(v["tree"][0].get("remote").is_none());
    assert!(v["tree"][0].get("mr").is_none());
}

#[test]
fn ls_without_remote_never_calls_glab() {
    let r = glab_stack();
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["ls"]);
    assert!(r.glab_calls().is_empty());
}

#[test]
fn all_has_short_flag() {
    let r = glab_stack();
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    assert_eq!(r.gsmr_ok(&["ls", "-a"]), r.gsmr_ok(&["ls", "--all"]));
    r.gsmr_ok(&["restack", "-a"]);
}

#[test]
fn remote_lookup_covers_missing_branches() {
    let r = glab_stack();
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.git(&["switch", "-q", "main"]);
    r.git(&["branch", "-q", "-D", "feat-b"]);
    crate::fixtures::fake_mr(&r, 7, "merged", "feat-b", "main");
    let v = r.gsmr_ok(&["ls", "--all", "--remote"]);
    let b = &v["tree"][0]["children"][0];
    assert_eq!(b["status"], "missing");
    assert_eq!(b["remote"]["state"], "merged");
}

#[test]
fn ls_remote_uses_one_graphql_call_for_the_stack() {
    let r = Repo::new().with_glab();
    r.git(&[
        "remote",
        "add",
        "origin",
        "git@gitlab.example.com:grp/proj.git",
    ]);
    r.branch("feat-a", 1);
    r.branch("feat-b", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "main"]);
    r.fake_graphql(
        r#"{"data":{"project":{
        "byIid":{"nodes":[]},
        "byBranch":{"nodes":[
          {"iid":"7","state":"opened","draft":true,"sourceBranch":"feat-a","targetBranch":"main",
           "detailedMergeStatus":"CI_STILL_RUNNING","webUrl":"https://gitlab.example.com/grp/proj/-/merge_requests/7",
           "headPipeline":{"status":"RUNNING"}}]}}}}"#,
    );
    let v = r.gsmr_ok(&["ls", "--remote", "--all"]);
    let nodes = v["tree"].as_array().unwrap();
    let a = nodes.iter().find(|n| n["name"] == "feat-a").unwrap();
    assert_eq!(a["mr"], 7);
    assert_eq!(a["remote"]["state"], "opened");
    assert_eq!(a["remote"]["draft"], true);
    assert_eq!(a["remote"]["merge_status"], "ci_still_running");
    assert_eq!(a["remote"]["pipeline"], "running");
    let b = nodes.iter().find(|n| n["name"] == "feat-b").unwrap();
    assert!(b.get("remote").is_none());
    let calls = r.glab_calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].starts_with("api graphql"), "{calls:?}");
    assert_eq!(r.state_json()["branches"]["feat-a"]["mr"], 7);
}

#[test]
fn ls_remote_falls_back_when_graphql_fails() {
    let r = Repo::new().with_glab();
    r.git(&[
        "remote",
        "add",
        "origin",
        "git@gitlab.example.com:grp/proj.git",
    ]);
    r.branch("feat-a", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    let m = r#"{"iid":5,"state":"opened","source_branch":"feat-a","target_branch":"main"}"#;
    r.fake_mr_list("feat-a", &format!("[{m}]"));
    r.fake_mr_view(5, m);
    let v = r.gsmr_ok(&["ls", "--remote"]);
    assert_eq!(v["tree"][0]["mr"], 5);
}
