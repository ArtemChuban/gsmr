//! `gsmr restack`: aligning branches onto their parents.

use crate::common::Repo;
use crate::fixtures::{chain, names, short_chain};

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
        out.contains("push with: git push --force-with-lease --force-if-includes origin feat-b"),
        "{out}"
    );
}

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
fn restack_after_trunk_moves_rebases_whole_short_chain() {
    let r = short_chain();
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
    std::fs::write(p.join("t"), "x").unwrap();
    r.git(&["-C", p.to_str().unwrap(), "add", "t"]);
    let before = r.rev("feat-b");
    assert_eq!(r.gsmr_err(&["restack"]), "branch_in_other_worktree");
    assert_eq!(r.rev("feat-b"), before);
    assert_eq!(r.current_branch(), "feat-a");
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
    assert_eq!(
        v["push"],
        "git push --force-with-lease --force-if-includes origin feat-b"
    );
    assert_ne!(r.rev("feat-b"), old_b);
    assert_eq!(r.git(&["rev-parse", "feat-b~1"]), r.rev("feat-a"));
    assert_eq!(r.git(&["symbolic-ref", "--short", "HEAD"]), "feat-b");
    assert_eq!(r.gsmr_ok(&["ls"])["tree"][0]["children"][0]["status"], "ok");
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
    assert_eq!(r.gsmr_ok(&["ls"])["tree"][0]["children"][0]["commits"], 3);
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
        r.gsmr_ok(&["ls", "--all"])["tree"][0]["children"][0]["status"],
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
fn restack_push_pushes_rewritten_branches() {
    let r = Repo::new().with_origin();
    r.branch("feat-a", 1);
    r.branch("feat-b", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.git(&["push", "-q", "origin", "feat-a", "feat-b"]);
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("a2");
    r.git(&["switch", "-q", "feat-b"]);
    let (code, out, _) = r.text(&["restack", "--push"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("pushed: feat-a, feat-b"), "{out}");
    assert!(!out.contains("push with"), "{out}");
    assert_eq!(r.git(&["rev-parse", "origin/feat-b"]), r.rev("feat-b"));
}

#[test]
fn restack_push_includes_the_amended_parent_and_survives_reruns() {
    let r = Repo::new().with_origin();
    r.branch("feat-a", 1);
    r.branch("feat-b", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.git(&["push", "-q", "origin", "feat-a", "feat-b"]);
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("a2");
    let v = r.gsmr_ok(&["restack"]);
    assert_eq!(names(&v["rewritten"]), ["feat-b"]);
    let push = "git push --force-with-lease --force-if-includes origin feat-a feat-b";
    assert_eq!(v["push"], push);
    // nothing left to rebase, but still not pushed
    let v = r.gsmr_ok(&["restack"]);
    assert_eq!(v["status"], "up_to_date");
    assert_eq!(v["push"], push);
    let v = r.gsmr_ok(&["restack", "--push"]);
    assert_eq!(names(&v["pushed"]), ["feat-a", "feat-b"]);
    assert_eq!(r.rev("origin/feat-a"), r.rev("feat-a"));
    assert!(r.gsmr_ok(&["restack"])["push"].is_null());
}

#[test]
fn unpublished_and_outdated_branches_are_not_offered_for_push() {
    let r = Repo::new().with_origin();
    r.branch("feat-a", 2);
    r.branch("feat-b", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.git(&["push", "-q", "origin", "feat-a"]);
    // the remote feat-a is ahead of the local one, feat-b is not on the remote
    let ahead = r.rev("feat-a");
    r.git(&["branch", "-q", "-f", "feat-a", "feat-a~1"]);
    r.gsmr_ok(&["track", "feat-b", "--base", "feat-a"]);
    let v = r.gsmr_ok(&["restack"]);
    assert_eq!(v["push"], serde_json::Value::Null, "{v}");
    assert_eq!(r.rev("origin/feat-a"), ahead);
}

#[test]
fn blocked_descendant_is_found_before_anything_is_rewritten() {
    let r = chain();
    r.git(&["switch", "-q", "main"]);
    r.commit("main 2");
    let wt = tempfile::tempdir().unwrap();
    let p = wt.path().join("wt");
    r.git(&["worktree", "add", "-q", p.to_str().unwrap(), "feat-b"]);
    r.git(&["-C", p.to_str().unwrap(), "bisect", "start"]);
    r.git(&["switch", "-q", "feat-a"]);
    let before = r.rev("feat-a");
    assert_eq!(r.gsmr_err(&["restack"]), "branch_in_other_worktree");
    assert_eq!(r.rev("feat-a"), before);
}

#[test]
fn failure_midway_reports_rewritten_branches() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    r.git(&["switch", "-q", "-c", "feat-b"]);
    r.write_commit("b", "b\n", "add b");
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.git(&["switch", "-q", "main"]);
    r.commit("main 2");
    r.git(&["switch", "-q", "feat-a"]);
    // a hook refuses to rebase feat-b
    let hook = r.path().join(".git/hooks/pre-rebase");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\n[ \"$2\" != feat-b ]\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, v) = r.gsmr(&["restack"]);
    assert_eq!(code, 1, "{v}");
    assert_eq!(v["error"]["code"], "git_failed");
    assert_eq!(names(&v["error"]["rewritten"]), ["feat-a"]);
    r.git(&["switch", "-q", "main"]);
    r.commit("main 3");
    r.git(&["switch", "-q", "feat-a"]);
    let (_, _, err) = r.text(&["restack"]);
    assert!(err.contains("already rewritten: feat-a"), "{err}");
}

/// Adds `main -> other (1) -> other-child (1)` next to the stack, stays on the
/// current branch and amends `other`, so that the neighbour needs a restack too.
fn neighbour(r: &crate::common::Repo) -> String {
    let back = r.current_branch();
    r.git(&["switch", "-q", "main"]);
    r.branch("other", 1);
    r.branch("other-child", 1);
    r.gsmr_ok(&["track", "other", "--parent", "main"]);
    r.gsmr_ok(&["track", "other-child", "--parent", "other"]);
    r.git(&["switch", "-q", "other"]);
    r.amend("other amended");
    r.git(&["switch", "-q", &back]);
    r.rev("other-child")
}

#[test]
fn named_branch_restacks_its_stack_from_another_branch() {
    let r = crate::fixtures::chain();
    let other = neighbour(&r);
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    r.git(&["switch", "-q", "other"]);
    let v = r.gsmr_ok(&["restack", "feat-a"]);
    assert_eq!(v["rewritten"], serde_json::json!(["feat-b"]));
    assert_eq!(r.current_branch(), "other");
    assert_eq!(r.rev("feat-b~1"), r.rev("feat-a"));
    assert_eq!(r.rev("other-child"), other);
}

#[test]
fn named_branch_from_a_detached_worktree_keeps_the_commit() {
    let r = crate::fixtures::chain();
    let other = neighbour(&r);
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    r.git(&["switch", "-q", "--detach", "main"]);
    let head = r.rev("HEAD");
    let (code, v) = r.gsmr(&["restack"]);
    assert_eq!(code, 1);
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("pass a branch name"), "{message}");
    let v = r.gsmr_ok(&["restack", "feat-b"]);
    assert_eq!(v["rewritten"], serde_json::json!(["feat-b"]));
    assert_eq!(r.current_branch(), "");
    assert_eq!(r.rev("HEAD"), head);
    assert_eq!(r.rev("other-child"), other);
}

#[test]
fn named_branch_conflict_returns_after_continue_and_abort() {
    for finish in ["continue", "abort"] {
        for detached in [false, true] {
            let r = crate::fixtures::conflicting();
            r.git(&["switch", "-q", "main"]);
            if detached {
                r.git(&["switch", "-q", "--detach", "main"]);
            }
            let head = r.rev("HEAD");
            let old_b = r.rev("feat-b");
            assert_eq!(r.gsmr_code(&["restack", "feat-b"]), 2);
            if finish == "continue" {
                std::fs::write(r.path().join("f"), "b\n").unwrap();
                r.git(&["add", "f"]);
                r.gsmr_ok(&["continue"]);
                assert_eq!(r.rev("feat-b~1"), r.rev("feat-a"));
                assert_eq!(r.rev("feat-c~1"), r.rev("feat-b"));
            } else {
                r.gsmr_ok(&["abort"]);
                assert_eq!(r.rev("feat-b"), old_b);
            }
            assert_eq!(r.current_branch(), if detached { "" } else { "main" });
            assert_eq!(r.rev("HEAD"), head, "{finish}, detached: {detached}");
        }
    }
}

#[test]
fn named_branch_errors() {
    let r = crate::fixtures::chain();
    assert_eq!(r.gsmr_err(&["restack", "main"]), "is_trunk");
    assert_eq!(r.gsmr_err(&["restack", "nope"]), "not_tracked");
    let (code, _, err) = r.text(&["restack", "feat-b", "--all"]);
    assert_eq!(code, 1);
    assert!(err.contains("cannot be used with"), "{err}");
}
