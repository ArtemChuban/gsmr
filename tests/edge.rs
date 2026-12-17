//! Edge cases of track / ls / restack / continue / abort.
mod common;

use common::Repo;
use serde_json::Value;

fn names(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect()
}

/// main -> feat-a (1) -> feat-b (1); on feat-b.
fn chain() -> Repo {
    let r = Repo::new();
    r.branch("feat-a", 1);
    r.branch("feat-b", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r
}

/// f conflicts in feat-b (and feat-c has 2 commits touching f and g).
fn conflicting() -> Repo {
    let r = Repo::new();
    r.write_commit("f", "base\n", "add f");
    r.branch("feat-a", 0);
    r.write_commit("f", "a\n", "a changes f");
    r.branch("feat-b", 0);
    r.write_commit("f", "b\n", "b changes f");
    r.write_commit("g", "b2\n", "b adds g");
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.git(&["switch", "-q", "feat-a"]);
    std::fs::write(r.path().join("f"), "a2\n").unwrap();
    r.git(&["commit", "-q", "-a", "--amend", "-m", "a again"]);
    r.git(&["switch", "-q", "feat-b"]);
    r
}

// ---------- track ----------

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
fn stale_lock_blocks_writers_with_state_error() {
    let r = chain();
    std::fs::write(r.path().join(".git/gsmr/state.lock"), "").unwrap();
    assert_eq!(r.gsmr_err(&["untrack", "feat-b"]), "state_error");
    assert_eq!(
        r.gsmr_err(&["track", "feat-b", "--parent", "main"]),
        "state_error"
    );
    // readers don't need the lock
    r.gsmr_ok(&["ls"]);
    std::fs::remove_file(r.path().join(".git/gsmr/state.lock")).unwrap();
    r.gsmr_ok(&["untrack", "feat-b"]);
}

#[test]
fn lock_file_is_removed_after_each_command() {
    let r = chain();
    r.gsmr_ok(&["restack"]);
    assert!(!r.path().join(".git/gsmr/state.lock").exists());
    let _ = r.gsmr_err(&["untrack", "feat-a"]); // has children
    assert!(!r.path().join(".git/gsmr/state.lock").exists());
}

#[test]
fn corrupt_and_future_state_are_errors() {
    let r = chain();
    let good = std::fs::read_to_string(r.state_path()).unwrap();
    std::fs::write(
        r.state_path(),
        good.replace("\"version\": 1", "\"version\": 2"),
    )
    .unwrap();
    assert_eq!(r.gsmr_err(&["ls"]), "state_error");
    std::fs::write(r.state_path(), "[]").unwrap();
    assert_eq!(r.gsmr_err(&["ls"]), "state_error");
    std::fs::write(r.state_path(), good).unwrap();
    r.gsmr_ok(&["ls"]);
}

#[test]
fn state_file_format_is_stable() {
    let r = chain();
    let st = r.state_json();
    assert_eq!(st["version"], 1);
    assert_eq!(st["trunk"], "main");
    assert_eq!(st["remote"], "origin");
    assert_eq!(st["branches"]["feat-b"]["parent"], "feat-a");
    assert_eq!(st["branches"]["feat-a"]["base"], r.rev("main"));
    assert!(st["branches"]["feat-a"].get("mr").is_none());
}

#[test]
fn state_is_shared_between_worktrees() {
    let r = chain();
    let wt = tempfile::tempdir().unwrap();
    let path = wt.path().join("wt");
    r.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "wt-branch",
        path.to_str().unwrap(),
        "main",
    ]);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .args(["ls", "--all", "--json"])
        .current_dir(&path)
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["tree"][0]["name"], "feat-a");
}

// ---------- ls ----------

#[test]
fn ls_json_shape() {
    let r = chain();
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
    assert!(out.contains("feat-b  missing"), "{out}");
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
    assert!(out.contains("feat-b  1 commit  needs-restack"), "{out}");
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
    assert!(
        out.contains("[opened, draft, ci_still_running, pipeline running]"),
        "{out}"
    );
    assert!(!out.contains("target-mismatch"), "{out}");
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

// ---------- restack ----------

#[test]
fn restack_all_covers_every_tree_and_restores_branch() {
    let r = chain();
    r.git(&["switch", "-q", "main"]);
    r.branch("solo", 1);
    r.gsmr_ok(&["track", "solo", "--parent", "main"]);
    r.git(&["switch", "-q", "main"]);
    r.commit("main 2");
    r.git(&["switch", "-q", "feat-b"]);
    let v = r.gsmr_ok(&["restack", "--all"]);
    assert_eq!(names(&v["rewritten"]).len(), 3);
    assert_eq!(r.current_branch(), "feat-b");
    let main = r.rev("main");
    assert_eq!(r.git(&["merge-base", "solo", "main"]), main);
    assert_eq!(r.git(&["merge-base", "feat-a", "main"]), main);
    let v = r.gsmr_ok(&["restack", "-a"]);
    assert_eq!(v["status"], "up_to_date");
}

#[test]
fn restack_default_scope_leaves_other_trees_alone() {
    let r = chain();
    r.git(&["switch", "-q", "main"]);
    r.branch("solo", 1);
    r.gsmr_ok(&["track", "solo", "--parent", "main"]);
    let solo = r.rev("solo");
    r.git(&["switch", "-q", "main"]);
    r.commit("main 2");
    r.git(&["switch", "-q", "feat-b"]);
    r.gsmr_ok(&["restack"]);
    assert_eq!(r.rev("solo"), solo);
}

#[test]
fn restack_on_detached_head_needs_all() {
    let r = chain();
    r.git(&["switch", "-q", "--detach", "feat-b"]);
    let (code, v) = r.gsmr(&["restack"]);
    assert_eq!(code, 1);
    assert!(v["error"]["message"].as_str().unwrap().contains("detached"));
    assert_eq!(r.gsmr_code(&["restack", "--all"]), 0);
    // still detached on the same commit afterwards
    assert_eq!(r.git(&["branch", "--show-current"]), "");
    assert_eq!(r.rev("HEAD"), r.rev("feat-b"));
}

#[test]
fn restack_from_trunk_or_untracked_branch_is_not_tracked() {
    let r = chain();
    r.git(&["switch", "-q", "main"]);
    assert_eq!(r.gsmr_err(&["restack"]), "not_tracked");
    r.branch("loose", 0);
    assert_eq!(r.gsmr_err(&["restack"]), "not_tracked");
    r.gsmr_ok(&["restack", "--all"]);
}

#[test]
fn restack_with_deleted_branch_reports_not_found_and_keeps_position() {
    let r = chain();
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("a2");
    r.git(&["branch", "-q", "-D", "feat-b"]);
    r.git(&["switch", "-q", "feat-a"]);
    let (code, v) = r.gsmr(&["restack"]);
    assert_eq!(code, 1);
    assert_eq!(v["error"]["code"], "branch_not_found");
    assert_eq!(r.current_branch(), "feat-a");
    assert!(!r.path().join(".git/gsmr/op.json").exists());
}

#[test]
fn restack_siblings_are_both_moved() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    r.branch("child-1", 1);
    r.git(&["switch", "-q", "feat-a"]);
    r.branch("child-2", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "child-1", "--parent", "feat-a"]);
    r.gsmr_ok(&["track", "child-2", "--parent", "feat-a"]);
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("a2");
    let v = r.gsmr_ok(&["restack"]);
    assert_eq!(names(&v["rewritten"]), ["child-1", "child-2"]);
    for c in ["child-1", "child-2"] {
        assert_eq!(r.rev(&format!("{c}~1")), r.rev("feat-a"));
    }
}

#[test]
fn restack_after_trunk_moves_rebases_whole_chain() {
    let r = chain();
    r.git(&["switch", "-q", "main"]);
    r.write_commit("m", "1\n", "main change");
    r.git(&["switch", "-q", "feat-b"]);
    let v = r.gsmr_ok(&["restack"]);
    assert_eq!(names(&v["rewritten"]), ["feat-a", "feat-b"]);
    assert_eq!(r.rev("feat-a~1"), r.rev("main"));
    assert_eq!(r.rev("feat-b~1"), r.rev("feat-a"));
    let st = r.state_json();
    assert_eq!(st["branches"]["feat-a"]["base"], r.rev("main"));
    assert_eq!(st["branches"]["feat-b"]["base"], r.rev("feat-a"));
}

#[test]
fn restack_is_blocked_by_dirty_tree_even_with_all() {
    let r = chain();
    r.write_commit("t", "1\n", "tracked file");
    std::fs::write(r.path().join("t"), "2\n").unwrap();
    assert_eq!(r.gsmr_err(&["restack", "--all"]), "dirty_worktree");
}

#[test]
fn untracked_files_do_not_block_restack() {
    let r = chain();
    std::fs::write(r.path().join("scratch.txt"), "x").unwrap();
    r.gsmr_ok(&["restack"]);
}

// ---------- continue / abort ----------

#[test]
fn restack_and_sync_blocked_while_operation_pending() {
    let r = conflicting();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    assert_eq!(r.gsmr_err(&["restack"]), "operation_in_progress");
    assert_eq!(r.gsmr_err(&["sync"]), "operation_in_progress");
    assert_eq!(
        r.gsmr_err(&["track", "feat-a", "--parent", "main"]),
        "operation_in_progress"
    );
}

#[test]
fn conflict_json_describes_the_stop() {
    let r = conflicting();
    let (code, v) = r.gsmr(&["restack"]);
    assert_eq!(code, 2);
    assert_eq!(v["ok"], false);
    assert_eq!(v["status"], "conflict");
    assert_eq!(v["operation"], "restack");
    assert_eq!(v["branch"], "feat-b");
    assert_eq!(v["onto"], "feat-a");
    assert_eq!(names(&v["files"]), ["f"]);
    assert_eq!(v["commit"]["subject"], "b changes f");
    assert!(v["next"].as_str().unwrap().contains("gsmr continue"));
    assert!(v["remaining"].as_array().unwrap().is_empty());
    assert!(r.path().join(".git/gsmr/op.json").exists());
}

#[test]
fn continue_with_unresolved_files_stays_stopped() {
    let r = conflicting();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    // nothing resolved, nothing added
    let (code, v) = r.gsmr(&["continue"]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["status"], "conflict");
    assert!(r.path().join(".git/gsmr/op.json").exists());
}

#[test]
fn second_commit_conflict_then_full_continue() {
    let r = conflicting();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    std::fs::write(r.path().join("f"), "resolved\n").unwrap();
    r.git(&["add", "f"]);
    let v = r.gsmr_ok(&["continue"]);
    assert_eq!(v["status"], "restacked");
    assert_eq!(names(&v["rewritten"]), ["feat-b"]);
    assert_eq!(r.current_branch(), "feat-b");
    assert_eq!(r.rev("feat-b~2"), r.rev("feat-a"));
    assert_eq!(
        r.state_json()["branches"]["feat-b"]["base"],
        r.rev("feat-a")
    );
    assert!(!r.path().join(".git/gsmr/op.json").exists());
    assert_eq!(r.git(&["show", "feat-b:g"]), "b2");
}

#[test]
fn continue_after_user_finished_rebase_by_hand() {
    let r = conflicting();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    std::fs::write(r.path().join("f"), "resolved\n").unwrap();
    r.git(&["add", "f"]);
    r.git(&["-c", "core.editor=true", "rebase", "--continue"]);
    let v = r.gsmr_ok(&["continue"]);
    assert_eq!(v["status"], "restacked");
    assert_eq!(
        r.state_json()["branches"]["feat-b"]["base"],
        r.rev("feat-a")
    );
}

#[test]
fn continue_after_user_aborted_rebase_by_hand_is_refused() {
    let r = conflicting();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    r.git(&["rebase", "--abort"]);
    let (code, v) = r.gsmr(&["continue"]);
    assert_eq!(code, 1);
    assert_eq!(v["error"]["code"], "git_failed");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("gsmr abort")
    );
    // op survives so that abort can clean up
    assert!(r.path().join(".git/gsmr/op.json").exists());
    r.gsmr_ok(&["abort"]);
}

#[test]
fn abort_restores_original_branch_and_state() {
    let r = conflicting();
    let before = r.rev("feat-b");
    let state_before = r.state_json();
    r.git(&["switch", "-q", "feat-b"]);
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    let v = r.gsmr_ok(&["abort"]);
    assert_eq!(v["status"], "aborted");
    assert_eq!(v["operation"], "restack");
    assert_eq!(v["branch"], "feat-b");
    assert_eq!(r.current_branch(), "feat-b");
    assert_eq!(r.rev("feat-b"), before);
    assert_eq!(r.state_json(), state_before);
    assert!(!r.path().join(".git/gsmr/op.json").exists());
    assert!(r.git(&["status", "--porcelain"]).is_empty());
    // can run again afterwards
    assert_eq!(r.gsmr_code(&["restack"]), 2);
}

#[test]
fn abort_after_user_aborted_rebase_by_hand_works() {
    let r = conflicting();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    r.git(&["rebase", "--abort"]);
    r.gsmr_ok(&["abort"]);
    assert_eq!(r.current_branch(), "feat-b");
}

#[test]
fn abort_from_detached_original_returns_to_detached_head() {
    let r = conflicting();
    let head = r.rev("feat-a");
    r.git(&["switch", "-q", "--detach", "feat-a"]);
    assert_eq!(r.gsmr_code(&["restack", "--all"]), 2);
    r.gsmr_ok(&["abort"]);
    assert_eq!(r.current_branch(), "");
    assert_eq!(r.rev("HEAD"), head);
}

#[test]
fn continue_then_remaining_queue_is_processed() {
    // feat-b conflicts, feat-c on top of it just has to follow
    let r = conflicting();
    r.git(&["switch", "-q", "feat-b"]);
    r.branch("feat-c", 1);
    r.gsmr_ok(&["track", "feat-c", "--parent", "feat-b"]);
    r.git(&["switch", "-q", "feat-b"]);
    let (code, v) = r.gsmr(&["restack"]);
    assert_eq!(code, 2);
    assert_eq!(names(&v["remaining"]), ["feat-c"]);
    std::fs::write(r.path().join("f"), "resolved\n").unwrap();
    r.git(&["add", "f"]);
    let v = r.gsmr_ok(&["continue"]);
    assert_eq!(names(&v["rewritten"]), ["feat-b", "feat-c"]);
    assert_eq!(r.rev("feat-c~1"), r.rev("feat-b"));
    assert_eq!(r.current_branch(), "feat-b");
}

#[test]
fn corrupt_op_file_is_a_state_error_for_continue_and_abort() {
    let r = chain();
    std::fs::write(r.path().join(".git/gsmr/op.json"), "junk").unwrap();
    assert_eq!(r.gsmr_err(&["continue"]), "state_error");
    assert_eq!(r.gsmr_err(&["abort"]), "state_error");
}

#[test]
fn branch_checked_out_elsewhere_is_not_clobbered() {
    let r = chain();
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("a2");
    r.git(&["switch", "-q", "main"]);
    let wt = tempfile::tempdir().unwrap();
    let p = wt.path().join("other");
    r.git(&["worktree", "add", "-q", p.to_str().unwrap(), "feat-b"]);
    r.git(&["switch", "-q", "feat-a"]);
    let before = r.rev("feat-b");
    assert_eq!(r.gsmr_err(&["restack"]), "branch_in_other_worktree");
    assert_eq!(r.rev("feat-b"), before);
    assert_eq!(r.current_branch(), "feat-a");
}
