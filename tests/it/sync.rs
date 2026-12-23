//! `gsmr sync`: trunk fast-forward, merged branches, retargeting.

use crate::common::Repo;
use crate::fixtures::{fake_mr, names};
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;

/// main -> feat-a (file a) -> feat-b (file b), pushed, checked out on `on`.
fn pushed_chain(on: &str) -> Repo {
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

/// main(f) -> feat-a (changes f) -> feat-b (adds b); upstream also changes f.
fn sync_conflicting() -> Repo {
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

/// main -> a -> b -> c, all pushed; checked out on `on`.
fn chain3(on: &str) -> Repo {
    let r = Repo::new().with_glab().with_origin();
    for (name, file) in [("a", "fa"), ("b", "fb"), ("c", "fc")] {
        r.git(&["switch", "-q", "-c", name]);
        r.write_commit(file, "x\n", &format!("add {file}"));
    }
    r.git(&["push", "-q", "origin", "a", "b", "c"]);
    r.gsmr_ok(&["track", "a", "--parent", "main"]);
    r.gsmr_ok(&["track", "b", "--parent", "a"]);
    r.gsmr_ok(&["track", "c", "--parent", "b"]);
    r.git(&["switch", "-q", on]);
    r
}

fn upstream_advance(r: &Repo, file: &str) {
    let up = r.upstream();
    up.write_commit(file, "u\n", &format!("upstream {file}"));
    up.git(&["push", "-q", "origin", "main"]);
}

/// Writes a glab stand-in with a custom body and returns its path (kept alive by `dir`).
fn custom_glab(dir: &tempfile::TempDir, body: &str) -> String {
    let p = dir.path().join("glab");
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.to_string_lossy().to_string()
}

#[test]
fn squash_merge_of_the_bottom_branch() {
    let r = pushed_chain("feat-b");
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
    assert_eq!(
        v["push"],
        "git push --force-with-lease --force-if-includes origin feat-b"
    );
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
    let r = pushed_chain("feat-a");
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
    let r = pushed_chain("feat-b");
    fake_mr(&r, 101, "closed", "feat-a", "main");
    fake_mr(&r, 102, "opened", "feat-b", "feat-a");
    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(v["status"], "up_to_date");
    assert!(r.git(&["branch", "--list", "feat-a"]).contains("feat-a"));
}

#[test]
fn conflict_then_continue_finishes_sync() {
    let r = sync_conflicting();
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
        "git push --force-with-lease --force-if-includes origin feat-a feat-b"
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
    let r = sync_conflicting();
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
    let r = pushed_chain("main");
    assert_eq!(r.gsmr_err(&["sync"]), "not_tracked");
    r.git(&["switch", "-q", "feat-a"]);
    std::fs::write(r.path().join("a"), "dirty\n").unwrap();
    assert_eq!(r.gsmr_err(&["sync"]), "dirty_worktree");
}

#[test]
fn glab_failure_changes_nothing() {
    let r = pushed_chain("feat-b");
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

#[test]
fn up_to_date_sync_changes_nothing() {
    let r = chain3("c");
    let before: Vec<_> = ["a", "b", "c"].iter().map(|b| r.rev(b)).collect();
    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(v["status"], "up_to_date");
    assert_eq!(v["trunk_updated"], false);
    assert!(v["warnings"].as_array().unwrap().is_empty());
    let after: Vec<_> = ["a", "b", "c"].iter().map(|b| r.rev(b)).collect();
    assert_eq!(before, after);
    let (_, out, _) = r.text(&["sync"]);
    assert!(out.contains("up to date"), "{out}");
}

#[test]
fn trunk_moves_and_stack_is_rebased() {
    let r = chain3("c");
    upstream_advance(&r, "u1");
    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(v["status"], "synced");
    assert_eq!(v["trunk_updated"], true);
    assert_eq!(names(&v["rewritten"]), ["a", "b", "c"]);
    assert_eq!(
        v["push"],
        "git push --force-with-lease --force-if-includes origin a b c"
    );
    // local main fast-forwarded, stack sits on top
    assert_eq!(r.rev("main"), r.rev("origin/main"));
    assert_eq!(r.rev("a~1"), r.rev("origin/main"));
    assert_eq!(r.rev("c~1"), r.rev("b"));
    assert_eq!(r.current_branch(), "c");
    let again = r.gsmr_ok(&["sync"]);
    assert_eq!(again["status"], "up_to_date");
}

#[test]
fn sync_text_output_lists_actions() {
    let r = chain3("c");
    upstream_advance(&r, "u1");
    let (code, out, _) = r.text(&["sync"]);
    assert_eq!(code, 0);
    assert!(out.contains("fast-forwarded `main`"), "{out}");
    assert!(out.contains("rewritten: a, b, c"), "{out}");
    assert!(
        out.contains("push with: git push --force-with-lease --force-if-includes origin a b c"),
        "{out}"
    );
}

#[test]
fn trunk_is_fast_forwarded_even_when_it_is_checked_out() {
    let r = chain3("a");
    r.git(&["switch", "-q", "main"]);
    upstream_advance(&r, "u1");
    // current branch `main` is not tracked
    assert_eq!(r.gsmr_err(&["sync"]), "not_tracked");
    let v = r.gsmr_ok(&["sync", "--all"]);
    assert_eq!(v["trunk_updated"], true);
    assert_eq!(r.rev("main"), r.rev("origin/main"));
    assert_eq!(r.current_branch(), "main");
}

#[test]
fn middle_branch_merged_reparents_child_onto_its_parent() {
    let r = chain3("c");
    fake_mr(&r, 11, "opened", "a", "main");
    fake_mr(&r, 12, "merged", "b", "a");
    fake_mr(&r, 13, "opened", "c", "b");
    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(names(&v["merged"]), ["b"]);
    assert_eq!(names(&v["deleted"]), ["b"]);
    assert_eq!(v["reparented"][0]["branch"], "c");
    assert_eq!(v["reparented"][0]["parent"], "a");
    assert_eq!(v["retargeted"][0]["mr"], 13);
    assert_eq!(v["retargeted"][0]["target"], "a");
    let ls = r.gsmr_ok(&["ls"]);
    assert_eq!(ls["tree"][0]["name"], "a");
    assert_eq!(ls["tree"][0]["children"][0]["name"], "c");
    assert!(r.git(&["branch", "--list", "b"]).is_empty());
}

#[test]
fn two_merged_branches_in_a_row_reparent_to_the_survivor() {
    let r = chain3("c");
    fake_mr(&r, 11, "merged", "a", "main");
    fake_mr(&r, 12, "merged", "b", "a");
    fake_mr(&r, 13, "opened", "c", "b");
    let v = r.gsmr_ok(&["sync"]);
    let mut merged = names(&v["merged"]);
    merged.sort();
    assert_eq!(merged, ["a", "b"]);
    assert_eq!(v["reparented"].as_array().unwrap().len(), 1);
    assert_eq!(v["reparented"][0]["parent"], "main");
    assert_eq!(v["retargeted"][0]["target"], "main");
    assert_eq!(r.current_branch(), "c");
    let ls = r.gsmr_ok(&["ls", "--all"]);
    assert_eq!(ls["tree"][0]["name"], "c");
    assert_eq!(ls["tree"][0]["parent"], "main");
}

#[test]
fn everything_merged_leaves_empty_tree_and_switches_to_trunk() {
    let r = chain3("c");
    fake_mr(&r, 11, "merged", "a", "main");
    fake_mr(&r, 12, "merged", "b", "a");
    fake_mr(&r, 13, "merged", "c", "b");
    let v = r.gsmr_ok(&["sync", "--all"]);
    assert_eq!(v["deleted"].as_array().unwrap().len(), 3);
    assert_eq!(r.current_branch(), "main");
    assert_eq!(r.gsmr_ok(&["ls"])["tree"].as_array().unwrap().len(), 0);
    assert!(r.state_json()["branches"].as_object().unwrap().is_empty());
}

#[test]
fn merged_branch_in_text_output() {
    let r = chain3("b");
    fake_mr(&r, 11, "merged", "a", "main");
    fake_mr(&r, 12, "opened", "b", "a");
    let (code, out, _) = r.text(&["sync"]);
    assert_eq!(code, 0);
    assert!(out.contains("merged, deleted: a"), "{out}");
    assert!(out.contains("re-parented `b` onto `main`"), "{out}");
    assert!(out.contains("retargeted !12 (`b`) to `main`"), "{out}");
}

#[test]
fn sync_default_scope_ignores_other_trees_but_all_covers_them() {
    let r = chain3("c");
    r.git(&["switch", "-q", "main"]);
    r.git(&["switch", "-q", "-c", "solo"]);
    r.write_commit("s", "s\n", "solo");
    r.git(&["push", "-q", "origin", "solo"]);
    r.gsmr_ok(&["track", "solo", "--parent", "main"]);
    fake_mr(&r, 21, "merged", "solo", "main");
    r.git(&["switch", "-q", "c"]);
    let v = r.gsmr_ok(&["sync"]);
    assert!(names(&v["merged"]).is_empty());
    assert!(r.git(&["branch", "--list", "solo"]).contains("solo"));
    let v = r.gsmr_ok(&["sync", "-a"]);
    assert_eq!(names(&v["merged"]), ["solo"]);
    assert!(r.git(&["branch", "--list", "solo"]).is_empty());
}

#[test]
fn sync_caches_mr_numbers() {
    let r = chain3("c");
    fake_mr(&r, 11, "opened", "a", "main");
    fake_mr(&r, 12, "opened", "b", "a");
    fake_mr(&r, 13, "opened", "c", "b");
    r.gsmr_ok(&["sync"]);
    let st = r.state_json();
    assert_eq!(st["branches"]["a"]["mr"], 11);
    assert_eq!(st["branches"]["b"]["mr"], 12);
    assert_eq!(st["branches"]["c"]["mr"], 13);
}

#[test]
fn sync_uses_cached_mr_without_listing() {
    let r = chain3("c");
    fake_mr(&r, 11, "opened", "a", "main");
    fake_mr(&r, 12, "opened", "b", "a");
    fake_mr(&r, 13, "opened", "c", "b");
    r.gsmr_ok(&["sync"]);
    let before = r.glab_calls().len();
    r.gsmr_ok(&["sync"]);
    let new = r.glab_calls().split_off(before);
    assert!(!new.is_empty());
    assert!(new.iter().all(|c| c.starts_with("mr view")), "{new:?}");
}

#[test]
fn mr_with_correct_target_is_not_retargeted() {
    let r = chain3("c");
    fake_mr(&r, 11, "opened", "a", "main");
    fake_mr(&r, 12, "opened", "b", "a");
    fake_mr(&r, 13, "opened", "c", "b");
    let v = r.gsmr_ok(&["sync"]);
    assert!(v["retargeted"].as_array().unwrap().is_empty());
    assert!(!r.glab_calls().iter().any(|c| c.starts_with("mr update")));
}

#[test]
fn wrong_target_is_retargeted_without_any_git_change() {
    let r = chain3("c");
    fake_mr(&r, 11, "opened", "a", "main");
    fake_mr(&r, 12, "opened", "b", "main"); // should be `a`
    fake_mr(&r, 13, "opened", "c", "b");
    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(v["status"], "synced");
    assert_eq!(v["retargeted"].as_array().unwrap().len(), 1);
    assert!(
        r.glab_calls()
            .contains(&"mr update 12 --target-branch a".to_string())
    );
    assert!(v["rewritten"].as_array().unwrap().is_empty());
}

#[test]
fn retarget_failure_is_a_warning_not_an_error() {
    let r = chain3("c");
    fake_mr(&r, 12, "opened", "b", "main");
    let dir = tempfile::tempdir().unwrap();
    // delegate everything to the fake glab, except `mr update`, which fails
    let fake = r.glab_path();
    let glab = custom_glab(
        &dir,
        &format!("[ \"$2\" = update ] && {{ echo denied >&2; exit 1; }}\nexec {fake} \"$@\""),
    );
    let (code, out, _) = r.raw(&["sync", "--json"], &[("GSMR_GLAB", &glab)]);
    assert_eq!(code, 0, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["retargeted"].as_array().unwrap().len(), 0);
    let w = names(&v["warnings"]);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("cannot retarget MR !12"), "{w:?}");
    let (_, text, _) = r.raw(&["sync"], &[("GSMR_GLAB", &glab)]);
    assert!(text.contains("warning: cannot retarget"), "{text}");
}

#[test]
fn lookup_failure_before_changes_leaves_everything_untouched() {
    let r = chain3("c");
    upstream_advance(&r, "u1");
    let before: Vec<_> = ["a", "b", "c"].iter().map(|b| r.rev(b)).collect();
    let state = r.state_json();
    let dir = tempfile::tempdir().unwrap();
    let glab = custom_glab(&dir, "echo 'boom' >&2; exit 1");
    let (code, out, _) = r.raw(&["sync", "--json"], &[("GSMR_GLAB", &glab)]);
    assert_eq!(code, 1);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["error"]["code"], "glab_failed");
    assert_eq!(
        before,
        ["a", "b", "c"].iter().map(|b| r.rev(b)).collect::<Vec<_>>()
    );
    assert_eq!(state, r.state_json());
    assert!(!r.path().join(".git/gsmr/op.json").exists());
}

#[test]
fn sync_without_remote_fails_on_fetch() {
    let r = Repo::new().with_glab();
    r.branch("a", 1);
    r.gsmr_ok(&["track", "a", "--parent", "main"]);
    assert_eq!(r.gsmr_err(&["sync"]), "git_failed");
}

#[test]
fn sync_on_detached_head_needs_all() {
    let r = chain3("c");
    r.git(&["switch", "-q", "--detach", "c"]);
    let (code, v) = r.gsmr(&["sync"]);
    assert_eq!(code, 1);
    assert!(v["error"]["message"].as_str().unwrap().contains("detached"));
    r.gsmr_ok(&["sync", "--all"]);
    assert_eq!(r.current_branch(), "");
}

#[test]
fn sync_refuses_dirty_tree() {
    let r = chain3("c");
    r.write_commit("t", "1\n", "t");
    std::fs::write(r.path().join("t"), "dirty\n").unwrap();
    assert_eq!(r.gsmr_err(&["sync"]), "dirty_worktree");
}

#[test]
fn merged_branch_checked_out_in_non_trunk_parent_switches_to_parent() {
    let r = chain3("b");
    fake_mr(&r, 11, "opened", "a", "main");
    fake_mr(&r, 12, "merged", "b", "a");
    fake_mr(&r, 13, "opened", "c", "b");
    r.gsmr_ok(&["sync"]);
    assert_eq!(r.current_branch(), "a");
    assert!(r.git(&["branch", "--list", "b"]).is_empty());
}

#[test]
fn conflict_during_sync_reports_operation_and_blocks_other_commands() {
    let r = Repo::new().with_glab().with_origin();
    r.write_commit("f", "base\n", "add f");
    r.git(&["push", "-q", "origin", "main"]);
    r.git(&["switch", "-q", "-c", "a"]);
    r.write_commit("f", "mine\n", "a edits f");
    r.git(&["push", "-q", "origin", "a"]);
    r.gsmr_ok(&["track", "a", "--parent", "main"]);
    let up = r.upstream();
    up.write_commit("f", "theirs\n", "upstream edits f");
    up.git(&["push", "-q", "origin", "main"]);
    let (code, v) = r.gsmr(&["sync"]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["operation"], "sync");
    assert_eq!(v["branch"], "a");
    assert_eq!(r.gsmr_err(&["restack"]), "operation_in_progress");
    let v = r.gsmr_ok(&["abort"]);
    assert_eq!(v["operation"], "sync");
    assert_eq!(r.current_branch(), "a");
}

#[test]
fn abort_after_sync_conflict_mentions_merged_branches_left_in_git() {
    // `a` is merged and untracked before b conflicts
    let r = Repo::new().with_glab().with_origin();
    r.write_commit("f", "base\n", "add f");
    r.git(&["push", "-q", "origin", "main"]);
    r.git(&["switch", "-q", "-c", "a"]);
    r.write_commit("fa", "a\n", "a");
    r.git(&["switch", "-q", "-c", "b"]);
    r.write_commit("f", "mine\n", "b edits f");
    r.git(&["push", "-q", "origin", "a", "b"]);
    r.gsmr_ok(&["track", "a", "--parent", "main"]);
    r.gsmr_ok(&["track", "b", "--parent", "a"]);
    fake_mr(&r, 1, "merged", "a", "main");
    fake_mr(&r, 2, "opened", "b", "a");
    let up = r.upstream();
    up.write_commit("fa", "a\n", "a squashed");
    up.write_commit("f", "theirs\n", "upstream edits f");
    up.git(&["push", "-q", "origin", "main"]);
    let (code, v) = r.gsmr(&["sync"]);
    assert_eq!(code, 2, "{v}");
    let (acode, out, _) = r.text(&["abort"]);
    assert_eq!(acode, 0);
    assert!(
        out.contains("merged branches left in git (no longer tracked): a"),
        "{out}"
    );
    assert!(r.git(&["branch", "--list", "a"]).contains('a'));
    assert!(r.state_json()["branches"].get("a").is_none());
}

#[test]
fn squash_merge_of_multi_commit_parent_with_overlapping_child() {
    let r = Repo::new().with_glab().with_origin();
    r.git(&["switch", "-q", "-c", "feat-a"]);
    r.write_commit("f", "a1\n", "a1");
    r.write_commit("f", "a1\na2\n", "a2");
    r.git(&["switch", "-q", "-c", "feat-b"]);
    r.write_commit("f", "a1\na2\nb\n", "b extends f");
    r.write_commit("g", "g\n", "b adds g");
    r.git(&["push", "-q", "origin", "feat-a", "feat-b"]);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    fake_mr(&r, 101, "merged", "feat-a", "main");
    fake_mr(&r, 102, "opened", "feat-b", "feat-a");
    // squash: both a-commits collapse into one with the final content of f
    let up = r.upstream();
    up.write_commit("f", "a1\na2\n", "feat-a (squashed)");
    up.git(&["push", "-q", "origin", "main"]);

    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(v["status"], "synced");
    assert_eq!(names(&v["rewritten"]), ["feat-b"]);
    assert_eq!(r.git(&["rev-list", "--count", "origin/main..feat-b"]), "2");
    assert_eq!(r.rev("feat-b~2"), r.rev("origin/main"));
    assert_eq!(r.git(&["show", "feat-b:f"]), "a1\na2\nb");
}

#[test]
fn restack_after_squash_merge_without_sync_changes_nothing() {
    let r = pushed_chain("feat-b");
    let up = r.upstream();
    up.write_commit("a", "a\n", "feat-a (squashed)");
    up.git(&["push", "-q", "origin", "main"]);
    r.git(&["fetch", "-q", "origin"]);
    let before = (r.rev("feat-a"), r.rev("feat-b"));
    let v = r.gsmr_ok(&["restack", "--all"]);
    assert_eq!(v["status"], "up_to_date");
    assert_eq!((r.rev("feat-a"), r.rev("feat-b")), before);
}

#[test]
fn push_command_uses_the_stored_remote_name() {
    let r = pushed_chain("feat-b");
    r.git(&["remote", "rename", "origin", "up"]);
    let st = r.state_path();
    let s = std::fs::read_to_string(&st)
        .unwrap()
        .replace("\"origin\"", "\"up\"");
    std::fs::write(&st, s).unwrap();
    r.git(&["switch", "-q", "feat-a"]);
    r.git(&[
        "commit",
        "-q",
        "--allow-empty",
        "--amend",
        "-m",
        "a amended",
    ]);
    let v = r.gsmr_ok(&["restack"]);
    assert_eq!(
        v["push"],
        "git push --force-with-lease --force-if-includes up feat-a feat-b"
    );
}

#[test]
fn sync_follows_a_renamed_default_branch() {
    let r = pushed_chain("feat-b");
    // the default branch was renamed on the remote: main -> develop
    r.git(&["push", "-q", "origin", "main:develop"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["remote", "set-head", "origin", "develop"]);
    fake_mr(&r, 101, "opened", "feat-a", "develop");
    fake_mr(&r, 102, "opened", "feat-b", "feat-a");

    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(v["status"], "synced");
    assert_eq!(v["trunk_changed"]["from"], "main");
    assert_eq!(v["trunk_changed"]["to"], "develop");
    assert_eq!(r.state_json()["trunk"], "develop");
    assert_eq!(r.state_json()["branches"]["feat-a"]["parent"], "develop");
    assert_eq!(r.state_json()["branches"]["feat-b"]["parent"], "feat-a");

    let (_, text, _) = r.text(&["ls"]);
    assert!(text.contains("feat-a"), "{text}");
    // second run: nothing left to follow
    let again = r.gsmr_ok(&["sync"]);
    assert_eq!(again["trunk_changed"], Value::Null);
    assert_eq!(again["status"], "up_to_date");
}

#[test]
fn sync_ignores_remote_head_that_was_not_fetched() {
    let r = pushed_chain("feat-b");
    // origin/HEAD points to a branch that does not exist on the remote
    r.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/gone",
    ]);
    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(v["trunk_changed"], Value::Null);
    assert_eq!(r.state_json()["trunk"], "main");
}

#[test]
fn sync_push_pushes_rewritten_branches() {
    let r = chain3("c");
    upstream_advance(&r, "u1");
    let v = r.gsmr_ok(&["sync", "--push"]);
    assert_eq!(names(&v["pushed"]), ["a", "b", "c"]);
    assert!(v["push"].is_null());
    for b in ["a", "b", "c"] {
        assert_eq!(r.rev(&format!("origin/{b}")), r.rev(b), "{b}");
    }
}

/// main -> a -> b, a is merged on the remote and has no local branch at all.
#[test]
fn merged_branch_missing_locally_is_untracked_and_children_follow() {
    let r = chain3("c");
    r.git(&["switch", "-q", "main"]);
    r.git(&["branch", "-q", "-D", "a"]);
    r.git(&["switch", "-q", "c"]);
    fake_mr(&r, 11, "merged", "a", "main");
    fake_mr(&r, 12, "opened", "b", "a");
    fake_mr(&r, 13, "opened", "c", "b");
    // a was squash-merged upstream
    let up = r.upstream();
    up.write_commit("fa", "x\n", "a (squashed)");
    up.git(&["push", "-q", "origin", "main"]);
    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(v["status"], "synced");
    assert_eq!(names(&v["merged"]), ["a"]);
    assert_eq!(v["deleted"].as_array().unwrap().len(), 0);
    assert_eq!(v["reparented"][0]["branch"], "b");
    assert_eq!(v["reparented"][0]["parent"], "main");
    assert_eq!(names(&v["rewritten"]), ["b", "c"]);
    assert!(
        r.glab_calls()
            .contains(&"mr update 12 --target-branch main".to_string()),
        "{:?}",
        r.glab_calls()
    );
    let ls = r.gsmr_ok(&["ls", "--all"]);
    assert_eq!(ls["tree"][0]["name"], "b");
    assert_eq!(ls["tree"][0]["parent"], "main");
    assert_eq!(ls["tree"][0]["status"], "ok");
    assert_eq!(ls["tree"][0]["children"][0]["name"], "c");
}

#[test]
fn missing_branch_with_open_mr_is_still_an_error() {
    let r = chain3("c");
    r.git(&["switch", "-q", "main"]);
    r.git(&["branch", "-q", "-D", "a"]);
    r.git(&["switch", "-q", "c"]);
    fake_mr(&r, 11, "opened", "a", "main");
    fake_mr(&r, 12, "opened", "b", "a");
    fake_mr(&r, 13, "opened", "c", "b");
    let (code, _, err) = r.text(&["sync"]);
    assert_ne!(code, 0);
    assert!(err.contains("does not exist in git"), "{err}");
}

#[test]
fn new_branch_reusing_the_name_of_a_merged_one_is_kept() {
    let r = pushed_chain("feat-a");
    let old = r.rev("feat-a");
    r.git(&["switch", "-q", "main"]);
    r.git(&["switch", "-q", "-c", "fix"]);
    r.write_commit("new", "new\n", "unpushed work");
    let tip = r.rev("fix");
    r.gsmr_ok(&["track", "fix", "--parent", "main"]);
    let mr = format!(
        r#"{{"iid":5,"state":"merged","source_branch":"fix","target_branch":"main","sha":"{old}"}}"#
    );
    r.fake_mr_list("fix", &format!("[{mr}]"));
    r.fake_mr_view(5, &mr);
    let v = r.gsmr_ok(&["sync"]);
    assert!(names(&v["merged"]).is_empty(), "{v}");
    assert!(names(&v["warnings"])[0].contains("MR !5"), "{v}");
    assert_eq!(r.rev("fix"), tip);
    assert!(r.state_json()["branches"].get("fix").is_some());
}

#[test]
fn commits_added_after_the_merge_are_kept() {
    let r = pushed_chain("feat-a");
    fake_mr(&r, 101, "merged", "feat-a", "main");
    fake_mr(&r, 102, "opened", "feat-b", "feat-a");
    r.write_commit("extra", "x\n", "after the merge");
    let up = r.upstream();
    up.write_commit("a", "a\n", "feat-a (squashed)");
    up.git(&["push", "-q", "origin", "main"]);
    let v = r.gsmr_ok(&["sync"]);
    assert!(names(&v["merged"]).is_empty(), "{v}");
    assert_eq!(names(&v["warnings"]).len(), 1, "{v}");
    assert_eq!(r.git(&["show", "feat-a:extra"]), "x");
}

#[test]
fn branch_rebased_by_gitlab_before_the_merge_is_still_merged() {
    let r = pushed_chain("feat-b");
    let up = r.upstream();
    up.write_commit("u", "u\n", "upstream");
    // GitLab rebases feat-a, keeps only refs/merge-requests/101/head, merges by fast-forward
    // a squash commit on top of it, so the local commits are not in the trunk
    up.git(&["switch", "-q", "feat-a"]);
    up.git(&["rebase", "-q", "main"]);
    let sha = up.git(&["rev-parse", "HEAD"]);
    up.git(&["push", "-q", "origin", "HEAD:refs/merge-requests/101/head"]);
    up.git(&["switch", "-q", "main"]);
    up.write_commit("a", "a\n", "feat-a (squashed)");
    up.git(&["push", "-q", "origin", "main"]);
    let mr = format!(
        r#"{{"iid":101,"state":"merged","source_branch":"feat-a","target_branch":"main","sha":"{sha}"}}"#
    );
    r.fake_mr_list("feat-a", &format!("[{mr}]"));
    r.fake_mr_view(101, &mr);
    fake_mr(&r, 102, "opened", "feat-b", "feat-a");
    let v = r.gsmr_ok(&["sync"]);
    assert_eq!(names(&v["deleted"]), ["feat-a"], "{v}");
    assert!(names(&v["warnings"]).is_empty(), "{v}");
}

#[test]
fn sync_push_does_not_overwrite_commits_of_others() {
    let r = chain3("c");
    let up = r.upstream();
    up.git(&["switch", "-q", "b"]);
    up.write_commit("theirs", "t\n", "colleague");
    up.git(&["push", "-q", "origin", "b"]);
    let theirs = up.git(&["rev-parse", "HEAD"]);
    upstream_advance(&r, "u1");
    let (code, v) = r.gsmr(&["sync", "--push"]);
    assert_eq!(code, 1, "{v}");
    assert_eq!(v["error"]["code"], "git_failed");
    assert_eq!(names(&v["error"]["rewritten"]), ["a", "b", "c"]);
    let remote = r.git(&["ls-remote", "origin", "refs/heads/b"]);
    assert!(remote.starts_with(&theirs), "{remote}");
}

#[test]
fn blocked_branch_stops_sync_before_merged_ones_are_untracked() {
    let r = chain3("a");
    fake_mr(&r, 11, "merged", "a", "main");
    fake_mr(&r, 12, "opened", "b", "a");
    fake_mr(&r, 13, "opened", "c", "b");
    let wt = tempfile::tempdir().unwrap();
    let p = wt.path().join("wt");
    r.git(&["worktree", "add", "-q", p.to_str().unwrap(), "c"]);
    std::fs::write(p.join("fc"), "dirty\n").unwrap();
    upstream_advance(&r, "u1");
    let before = r.rev("b");
    assert_eq!(r.gsmr_err(&["sync"]), "branch_in_other_worktree");
    assert_eq!(r.rev("b"), before);
    assert!(r.state_json()["branches"].get("a").is_some());
}
