//! Conflicts and `gsmr continue` / `gsmr abort`.

use crate::common::Repo;
use crate::fixtures::{chain, conflicting, conflicting_extra_commit, names};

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

#[test]
fn restack_and_sync_blocked_while_operation_pending() {
    let r = conflicting_extra_commit();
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
    let r = conflicting_extra_commit();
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
    let r = conflicting_extra_commit();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    // nothing resolved, nothing added
    let (code, v) = r.gsmr(&["continue"]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["status"], "conflict");
    assert!(r.path().join(".git/gsmr/op.json").exists());
}

#[test]
fn second_commit_conflict_then_full_continue() {
    let r = conflicting_extra_commit();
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
    let r = conflicting_extra_commit();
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
fn continue_after_user_aborted_rebase_by_hand_starts_it_again() {
    let r = conflicting_extra_commit();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    r.git(&["rebase", "--abort"]);
    let (code, v) = r.gsmr(&["continue"]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["branch"], "feat-b");
    r.gsmr_ok(&["abort"]);
}

#[test]
fn continue_is_refused_when_the_branch_was_moved_instead() {
    let r = conflicting_extra_commit();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    r.git(&["rebase", "--abort"]);
    r.git(&["commit", "-q", "--allow-empty", "-m", "moved"]);
    let (code, v) = r.gsmr(&["continue"]);
    assert_eq!(code, 1);
    assert_eq!(v["error"]["code"], "git_failed");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("gsmr abort"), "{message}");
    // op survives so that abort can clean up
    assert!(r.path().join(".git/gsmr/op.json").exists());
    r.gsmr_ok(&["abort"]);
}

#[test]
fn abort_restores_original_branch_and_state() {
    let r = conflicting_extra_commit();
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
    let r = conflicting_extra_commit();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    r.git(&["rebase", "--abort"]);
    r.gsmr_ok(&["abort"]);
    assert_eq!(r.current_branch(), "feat-b");
}

#[test]
fn abort_from_detached_original_returns_to_detached_head() {
    let r = conflicting_extra_commit();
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
    let r = conflicting_extra_commit();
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
        "git push --force-with-lease --force-if-includes origin feat-b feat-c"
    );
    assert!(!r.path().join(".git/gsmr/op.json").exists());
    assert_eq!(r.git(&["symbolic-ref", "--short", "HEAD"]), "feat-b");
    assert_eq!(r.git(&["rev-parse", "feat-b~1"]), r.rev("feat-a"));
    assert_eq!(r.git(&["rev-parse", "feat-c~1"]), r.rev("feat-b"));
    let log = r.gsmr_ok(&["ls"]);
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
        r.gsmr_ok(&["ls"])["tree"][0]["children"][0]["status"],
        "needs-restack"
    );
    assert_eq!(r.gsmr_err(&["abort"]), "no_operation");
    assert_eq!(r.gsmr_err(&["continue"]), "no_operation");
}
