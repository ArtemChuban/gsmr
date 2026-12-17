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

fn names(v: &serde_json::Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect()
}

/// main(f) -> feat-a (f=a) -> feat-b (f=b) -> feat-c (g), amended feat-a so that
/// feat-b conflicts. Checked out on feat-b.
fn conflicting() -> Repo {
    let r = Repo::new();
    r.write_commit("f", "base\n", "add f");
    r.branch("feat-a", 0);
    r.write_commit("f", "a\n", "a changes f");
    r.branch("feat-b", 0);
    r.write_commit("f", "b\n", "b changes f");
    r.branch("feat-c", 0);
    r.write_commit("g", "c\n", "c adds g");
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.gsmr_ok(&["track", "feat-c", "--parent", "feat-b"]);
    r.git(&["switch", "-q", "feat-a"]);
    std::fs::write(r.path().join("f"), "a2\n").unwrap();
    r.git(&["commit", "-q", "-a", "--amend", "-m", "a changes f again"]);
    r.git(&["switch", "-q", "feat-b"]);
    r
}

#[test]
fn restack_after_amend_in_the_middle() {
    let r = chain();
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    r.git(&["switch", "-q", "feat-b"]);
    let old_b = r.rev("feat-b");
    let v = r.gsmr_ok(&["restack"]);
    assert_eq!(v["status"], "restacked");
    assert_eq!(names(&v["rewritten"]), ["feat-b"]);
    assert_eq!(v["push"], "git push --force-with-lease origin feat-b");
    assert_ne!(r.rev("feat-b"), old_b);
    assert_eq!(r.git(&["rev-parse", "feat-b~1"]), r.rev("feat-a"));
    assert_eq!(r.git(&["symbolic-ref", "--short", "HEAD"]), "feat-b");
    assert_eq!(
        r.gsmr_ok(&["log"])["tree"][0]["children"][0]["status"],
        "ok"
    );
    // idempotent
    let again = r.gsmr_ok(&["restack"]);
    assert_eq!(again["status"], "up_to_date");
    assert_eq!(again["push"], serde_json::Value::Null);
}

#[test]
fn restack_moves_exactly_own_commits() {
    let r = Repo::new();
    r.branch("feat-a", 2);
    r.branch("feat-b", 3);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.git(&["switch", "-q", "feat-a"]);
    r.git(&["reset", "-q", "--hard", "HEAD~1"]);
    r.commit("replacement 1");
    r.commit("replacement 2");
    r.git(&["switch", "-q", "feat-b"]);
    r.gsmr_ok(&["restack"]);
    assert_eq!(r.git(&["rev-list", "--count", "feat-a..feat-b"]), "3");
    assert_eq!(r.git(&["rev-list", "--count", "main..feat-a"]), "3");
    assert_eq!(r.gsmr_ok(&["log"])["tree"][0]["children"][0]["commits"], 3);
}

#[test]
fn default_scope_is_the_current_stack_all_covers_siblings() {
    let r = chain();
    r.git(&["switch", "-q", "feat-a"]);
    r.branch("feat-b2", 1);
    r.gsmr_ok(&["track", "feat-b2", "--parent", "feat-a"]);
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    let (old_b, old_b2) = (r.rev("feat-b"), r.rev("feat-b2"));

    r.git(&["switch", "-q", "feat-b"]);
    let v = r.gsmr_ok(&["restack"]);
    assert_eq!(names(&v["rewritten"]), ["feat-b"]);
    assert_ne!(r.rev("feat-b"), old_b);
    assert_eq!(r.rev("feat-b2"), old_b2);

    let v = r.gsmr_ok(&["restack", "--all"]);
    assert_eq!(names(&v["rewritten"]), ["feat-b2"]);
    assert_eq!(r.git(&["rev-parse", "feat-b2~1"]), r.rev("feat-a"));
}

#[test]
fn branch_moved_by_hand_only_updates_base() {
    let r = chain();
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    r.git(&["rebase", "-q", "--onto", "feat-a", "HEAD@{1}", "feat-b"]);
    let tip = r.rev("feat-b");
    let v = r.gsmr_ok(&["restack"]);
    assert_eq!(names(&v["updated"]), ["feat-b"]);
    assert!(names(&v["rewritten"]).is_empty());
    assert_eq!(r.rev("feat-b"), tip);
    assert_eq!(
        r.gsmr_ok(&["log", "--all"])["tree"][0]["children"][0]["status"],
        "ok"
    );
}

#[test]
fn lost_base_is_recovered_from_parent_reflog() {
    let r = chain();
    r.git(&["switch", "-q", "main"]);
    r.git(&["switch", "-q", "-c", "stray"]);
    r.commit("stray");
    let stray = r.rev("stray");
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    r.git(&["branch", "-q", "-D", "stray"]);
    // corrupt the base of feat-b
    let path = r.path().join(".git/gsmr/state.json");
    let old_a = r.rev("feat-a@{1}");
    let raw = std::fs::read_to_string(&path)
        .unwrap()
        .replace(&old_a, &stray);
    std::fs::write(&path, raw).unwrap();
    r.git(&["switch", "-q", "feat-b"]);
    let v = r.gsmr_ok(&["restack"]);
    assert_eq!(names(&v["rewritten"]), ["feat-b"]);
    assert_eq!(r.git(&["rev-list", "--count", "feat-a..feat-b"]), "1");
}

#[test]
fn lost_base_without_reflog_is_an_error() {
    let r = chain();
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    r.git(&["reflog", "expire", "--expire=now", "--all"]);
    let path = r.path().join(".git/gsmr/state.json");
    r.git(&["switch", "-q", "main"]);
    r.git(&["switch", "-q", "-c", "stray"]);
    r.commit("stray");
    // base of feat-b -> a commit that is not an ancestor of it
    let old_a = r.rev("feat-b~1");
    let raw = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, raw.replace(&old_a, &r.rev("stray"))).unwrap();
    r.git(&["switch", "-q", "feat-b"]);
    assert_eq!(r.gsmr_err(&["restack"]), "base_lost");
    assert_eq!(r.git(&["symbolic-ref", "--short", "HEAD"]), "feat-b");
}

#[test]
fn conflict_then_continue() {
    let r = conflicting();
    let v = {
        let (code, v) = r.gsmr(&["restack"]);
        assert_eq!(code, 2, "{v}");
        v
    };
    assert_eq!(v["ok"], false);
    assert_eq!(v["status"], "conflict");
    assert_eq!(v["operation"], "restack");
    assert_eq!(v["branch"], "feat-b");
    assert_eq!(v["onto"], "feat-a");
    assert_eq!(names(&v["files"]), ["f"]);
    assert_eq!(names(&v["remaining"]), ["feat-c"]);
    assert_eq!(v["commit"]["subject"], "b changes f");
    assert!(v["next"].as_str().unwrap().contains("gsmr continue"));
    assert!(r.path().join(".git/gsmr/op.json").exists());

    assert_eq!(r.gsmr_err(&["restack"]), "operation_in_progress");

    // unresolved: stops again
    let (code, v) = r.gsmr(&["continue"]);
    assert_eq!(code, 2);
    assert_eq!(v["status"], "conflict");

    std::fs::write(r.path().join("f"), "resolved\n").unwrap();
    r.git(&["add", "f"]);
    let v = r.gsmr_ok(&["continue"]);
    assert_eq!(v["status"], "restacked");
    assert_eq!(names(&v["rewritten"]), ["feat-b", "feat-c"]);
    assert_eq!(
        v["push"],
        "git push --force-with-lease origin feat-b feat-c"
    );
    assert!(!r.path().join(".git/gsmr/op.json").exists());
    assert_eq!(r.git(&["symbolic-ref", "--short", "HEAD"]), "feat-b");
    assert_eq!(r.git(&["rev-parse", "feat-b~1"]), r.rev("feat-a"));
    assert_eq!(r.git(&["rev-parse", "feat-c~1"]), r.rev("feat-b"));
    let log = r.gsmr_ok(&["log"]);
    assert_eq!(log["tree"][0]["children"][0]["status"], "ok");
    assert_eq!(log["tree"][0]["children"][0]["children"][0]["status"], "ok");
}

#[test]
fn second_conflict_after_continue_is_reported() {
    let r = conflicting();
    // make feat-c conflict with the resolved feat-b too
    r.git(&["switch", "-q", "feat-c"]);
    r.git(&["reset", "-q", "--hard", "HEAD~1"]);
    r.write_commit("f", "c\n", "c changes f");
    r.git(&["switch", "-q", "feat-b"]);
    let (code, v) = r.gsmr(&["restack"]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["branch"], "feat-b");
    std::fs::write(r.path().join("f"), "resolved\n").unwrap();
    r.git(&["add", "f"]);
    let (code, v) = r.gsmr(&["continue"]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["branch"], "feat-c");
    assert!(names(&v["remaining"]).is_empty());
    std::fs::write(r.path().join("f"), "resolved again\n").unwrap();
    r.git(&["add", "f"]);
    let v = r.gsmr_ok(&["continue"]);
    assert_eq!(names(&v["rewritten"]), ["feat-b", "feat-c"]);
}

#[test]
fn conflict_then_abort() {
    let r = conflicting();
    let (b, c) = (r.rev("feat-b"), r.rev("feat-c"));
    let (code, _) = r.gsmr(&["restack"]);
    assert_eq!(code, 2);
    let v = r.gsmr_ok(&["abort"]);
    assert_eq!(v["status"], "aborted");
    assert!(!r.path().join(".git/gsmr/op.json").exists());
    assert_eq!(r.git(&["symbolic-ref", "--short", "HEAD"]), "feat-b");
    assert_eq!((r.rev("feat-b"), r.rev("feat-c")), (b, c));
    assert_eq!(
        r.gsmr_ok(&["log"])["tree"][0]["children"][0]["status"],
        "needs-restack"
    );
    assert_eq!(r.gsmr_err(&["abort"]), "no_operation");
    assert_eq!(r.gsmr_err(&["continue"]), "no_operation");
}

#[test]
fn restack_refuses_dirty_tree_and_untracked_current_branch() {
    let r = chain();
    std::fs::write(r.path().join("f"), "x").unwrap();
    r.git(&["add", "f"]);
    assert_eq!(r.gsmr_err(&["restack"]), "dirty_worktree");
    r.git(&["reset", "-q", "--hard"]);
    r.git(&["switch", "-q", "main"]);
    assert_eq!(r.gsmr_err(&["restack"]), "not_tracked");
    assert_eq!(r.gsmr_ok(&["restack", "--all"])["status"], "up_to_date");
}

#[test]
fn branch_checked_out_in_another_worktree() {
    let r = chain();
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    let wt = tempfile::tempdir().unwrap();
    let wt_path = wt.path().join("wt");
    r.git(&["worktree", "add", "-q", wt_path.to_str().unwrap(), "feat-b"]);
    assert_eq!(r.gsmr_err(&["restack"]), "branch_in_other_worktree");
    assert_eq!(r.git(&["symbolic-ref", "--short", "HEAD"]), "feat-a");
}
