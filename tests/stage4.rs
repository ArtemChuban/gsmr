mod common;

use common::Repo;
use serde_json::Value;

fn mr(iid: u32, state: &str, source: &str, target: &str) -> String {
    format!(
        r#"{{"iid":{iid},"state":"{state}","source_branch":"{source}","target_branch":"{target}"}}"#
    )
}

fn fake_mr(r: &Repo, iid: u32, state: &str, source: &str, target: &str) {
    let m = mr(iid, state, source, target);
    r.fake_mr_list(source, &format!("[{m}]"));
    r.fake_mr_view(iid, &m);
}

fn names(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect()
}

/// main -> feat-a (file a) -> feat-b (file b), pushed, checked out on `on`.
fn chain(on: &str) -> Repo {
    let r = Repo::new().with_glab().with_origin();
    r.git(&["switch", "-q", "-c", "feat-a"]);
    r.write_commit("a", "a\n", "add a");
    r.git(&["switch", "-q", "-c", "feat-b"]);
    r.write_commit("b", "b\n", "add b");
    r.git(&["push", "-q", "origin", "feat-a", "feat-b"]);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.git(&["switch", "-q", on]);
    r
}

#[test]
fn squash_merge_of_the_bottom_branch() {
    let r = chain("feat-b");
    fake_mr(&r, 101, "merged", "feat-a", "main");
    fake_mr(&r, 102, "opened", "feat-b", "feat-a");
    // somebody squash-merges feat-a (a different commit with the same content)
    let up = r.upstream();
    up.write_commit("a", "a\n", "feat-a (squashed)");
    up.git(&["push", "-q", "origin", "main"]);

    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(v["status"], "synced");
    assert_eq!(names(&v["merged"]), ["feat-a"]);
    assert_eq!(names(&v["deleted"]), ["feat-a"]);
    assert_eq!(v["reparented"][0]["branch"], "feat-b");
    assert_eq!(v["reparented"][0]["parent"], "main");
    assert_eq!(names(&v["rewritten"]), ["feat-b"]);
    assert_eq!(v["push"], "git push --force-with-lease origin feat-b");
    assert_eq!(v["retargeted"][0]["mr"], 102);
    assert_eq!(v["retargeted"][0]["target"], "main");

    assert!(
        r.glab_calls()
            .contains(&"mr update 102 --target-branch main".to_string()),
        "{:?}",
        r.glab_calls()
    );
    assert!(!r.git(&["branch", "--list", "feat-a"]).contains("feat-a"));
    assert_eq!(r.rev("feat-b~1"), r.rev("origin/main"));
    assert_eq!(r.git(&["symbolic-ref", "--short", "HEAD"]), "feat-b");
    let ls = r.gsmr_ok(&["ls"]);
    assert_eq!(ls["tree"][0]["name"], "feat-b");
    assert_eq!(ls["tree"][0]["parent"], "main");
    assert_eq!(ls["tree"][0]["commits"], 1);

    // idempotent; the retarget is not repeated once GitLab reports the new target
    fake_mr(&r, 102, "opened", "feat-b", "main");
    let again = r.gsmr_ok(&["sync"]);
    assert_eq!(again["status"], "up_to_date");
    assert_eq!(again["retargeted"].as_array().unwrap().len(), 0);
}

#[test]
fn merged_without_mr_is_found_by_ancestry() {
    let r = chain("feat-a");
    // plain fast-forward merge of feat-a, no merge request known to glab
    let up = r.upstream();
    up.git(&["merge", "-q", "--ff-only", "origin/feat-a"]);
    up.git(&["push", "-q", "origin", "main"]);

    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(names(&v["merged"]), ["feat-a"]);
    assert_eq!(names(&v["deleted"]), ["feat-a"]);
    // the checked-out merged branch was left for its parent
    assert_eq!(r.git(&["symbolic-ref", "--short", "HEAD"]), "main");
    // feat-b already sits on the new main: nothing to rewrite
    assert_eq!(v["rewritten"].as_array().unwrap().len(), 0);
    assert_eq!(v["push"], Value::Null);
    let ls = r.gsmr_ok(&["ls", "--all"]);
    assert_eq!(ls["tree"][0]["name"], "feat-b");
    assert_eq!(ls["tree"][0]["status"], "ok");
}

#[test]
fn branch_without_own_commits_is_not_considered_merged() {
    let r = Repo::new().with_glab().with_origin();
    r.git(&["switch", "-q", "-c", "empty"]);
    r.gsmr_ok(&["track", "empty", "--parent", "main"]);
    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(v["status"], "up_to_date");
    assert_eq!(v["merged"].as_array().unwrap().len(), 0);
    assert!(r.git(&["branch", "--list", "empty"]).contains("empty"));
}

#[test]
fn closed_mr_is_not_merged() {
    let r = chain("feat-b");
    fake_mr(&r, 101, "closed", "feat-a", "main");
    fake_mr(&r, 102, "opened", "feat-b", "feat-a");
    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(v["status"], "up_to_date");
    assert!(r.git(&["branch", "--list", "feat-a"]).contains("feat-a"));
}

/// main(f) -> feat-a (changes f) -> feat-b (adds b); upstream also changes f.
fn conflicting() -> Repo {
    let r = Repo::new().with_glab();
    r.write_commit("f", "base\n", "add f");
    let r = r.with_origin();
    r.git(&["switch", "-q", "-c", "feat-a"]);
    r.write_commit("f", "mine\n", "a changes f");
    r.git(&["switch", "-q", "-c", "feat-b"]);
    r.write_commit("b", "b\n", "add b");
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    fake_mr(&r, 101, "opened", "feat-a", "main");
    fake_mr(&r, 102, "opened", "feat-b", "main"); // wrong target, fixed by sync
    let up = r.upstream();
    up.write_commit("f", "theirs\n", "main changes f");
    up.git(&["push", "-q", "origin", "main"]);
    r
}

#[test]
fn conflict_then_continue_finishes_sync() {
    let r = conflicting();
    let (code, v) = r.gsmr(&["sync"]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["status"], "conflict");
    assert_eq!(v["operation"], "sync");
    assert_eq!(v["branch"], "feat-a");
    assert_eq!(names(&v["files"]), ["f"]);
    assert_eq!(names(&v["remaining"]), ["feat-b"]);
    assert_eq!(r.gsmr_err(&["sync"]), "operation_in_progress");

    std::fs::write(r.path().join("f"), "resolved\n").unwrap();
    r.git(&["add", "f"]);
    let v = r.gsmr_ok(&["continue"]);
    assert_eq!(v["operation"], "sync");
    assert_eq!(v["status"], "synced");
    assert_eq!(names(&v["rewritten"]), ["feat-a", "feat-b"]);
    assert_eq!(
        v["push"],
        "git push --force-with-lease origin feat-a feat-b"
    );
    // feat-b's MR was retargeted from main to its parent
    assert_eq!(v["retargeted"][0]["mr"], 102);
    assert_eq!(v["retargeted"][0]["target"], "feat-a");
    assert_eq!(r.rev("feat-a~1"), r.rev("origin/main"));
    assert_eq!(r.rev("feat-b~1"), r.rev("feat-a"));
    assert_eq!(r.git(&["symbolic-ref", "--short", "HEAD"]), "feat-b");
}

#[test]
fn conflict_then_abort() {
    let r = conflicting();
    let old_a = r.rev("feat-a");
    let (code, _) = r.gsmr(&["sync"]);
    assert_eq!(code, 2);
    let v = r.gsmr_ok(&["abort"]);
    assert_eq!(v["operation"], "sync");
    assert_eq!(r.rev("feat-a"), old_a);
    assert_eq!(r.git(&["symbolic-ref", "--short", "HEAD"]), "feat-b");
    assert!(r.glab_calls().iter().all(|c| !c.starts_with("mr update")));
}

#[test]
fn sync_requires_a_tracked_branch_and_a_clean_tree() {
    let r = chain("main");
    assert_eq!(r.gsmr_err(&["sync"]), "not_tracked");
    r.git(&["switch", "-q", "feat-a"]);
    std::fs::write(r.path().join("a"), "dirty\n").unwrap();
    assert_eq!(r.gsmr_err(&["sync"]), "dirty_worktree");
}

#[test]
fn glab_failure_changes_nothing() {
    let r = chain("feat-b");
    // no fake MR files: `mr view` of a cached IID fails
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    let before = r.gsmr_ok(&["ls"]);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .args(["sync", "--json"])
        .current_dir(r.path())
        .env("GSMR_GLAB", "/nonexistent/glab")
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"]["code"], "glab_failed");
    assert_eq!(r.gsmr_ok(&["ls"]), before);
}
