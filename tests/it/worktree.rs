//! Operations in repositories with several worktrees.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::common::Repo;
use crate::fixtures::{conflicting, fake_mr, names};

/// An extra worktree of `r`, removed with its directory.
pub struct Worktree {
    _dir: tempfile::TempDir,
    pub path: PathBuf,
}

impl Worktree {
    pub fn add(r: &Repo, args: &[&str]) -> Worktree {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("wt");
        let mut full = vec!["worktree", "add", "-q"];
        full.extend(args.iter().take(args.len() - 1));
        full.push(path.to_str().unwrap());
        full.push(args.last().unwrap());
        r.git(&full);
        Worktree { _dir: dir, path }
    }

    pub fn str(&self) -> &str {
        self.path.to_str().unwrap()
    }
}

fn root(r: &Repo) -> String {
    r.path().canonicalize().unwrap().display().to_string()
}

fn op_path(r: &Repo) -> PathBuf {
    r.path().join(".git/gsmr/op.json")
}

fn rebasing(r: &Repo, worktree: &Path) -> bool {
    let dir = r.git(&[
        "-C",
        worktree.to_str().unwrap(),
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "rebase-merge",
    ]);
    Path::new(&dir).exists()
}

/// Removes the fields added after 0.2.4 from `op.json`.
fn downgrade_op(r: &Repo) {
    let mut op: Value =
        serde_json::from_str(&std::fs::read_to_string(op_path(r)).unwrap()).unwrap();
    op.as_object_mut().unwrap().remove("worktree");
    op["current"].as_object_mut().unwrap().remove("worktree");
    std::fs::write(op_path(r), op.to_string()).unwrap();
}

fn resolve(r: &Repo, worktree: &str) {
    std::fs::write(Path::new(worktree).join("f"), "resolved\n").unwrap();
    r.git(&["-C", worktree, "add", "f"]);
}

#[test]
fn conflict_output_and_blocked_commands_name_the_worktree() {
    let r = conflicting();
    let (code, v) = r.gsmr(&["restack"]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["worktree"], root(&r));
    let (_, v) = r.gsmr(&["restack"]);
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains(&root(&r)), "{message}");
    let (code, out, _) = r.text(&["continue"]);
    assert_eq!(code, 2);
    assert!(out.contains(&format!("worktree: {}", root(&r))), "{out}");
}

#[test]
fn continue_from_another_worktree() {
    let r = conflicting();
    let w2 = Worktree::add(&r, &["--detach", "main"]);
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    let (code, v) = r.gsmr_in(&w2.path, &["continue"]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["worktree"], root(&r));
    assert_eq!(names(&v["files"]), ["f"]);
    resolve(&r, &root(&r));
    let (code, v) = r.gsmr_in(&w2.path, &["continue"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(names(&v["rewritten"]), ["feat-b", "feat-c"]);
    assert_eq!(r.current_branch(), "feat-b");
    assert_eq!(r.rev("feat-c~1"), r.rev("feat-b"));
    assert!(!op_path(&r).exists());
}

#[test]
fn abort_from_another_worktree() {
    let r = conflicting();
    let before = r.rev("feat-b");
    let w2 = Worktree::add(&r, &["--detach", "main"]);
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    let (code, v) = r.gsmr_in(&w2.path, &["abort"]);
    assert_eq!(code, 0, "{v}");
    assert!(!rebasing(&r, r.path()));
    assert_eq!(r.current_branch(), "feat-b");
    assert_eq!(r.rev("feat-b"), before);
    assert!(!op_path(&r).exists());
}

#[test]
fn git_environment_of_a_hook_does_not_redirect_commands() {
    let r = conflicting();
    let w2 = Worktree::add(&r, &["--detach", "main"]);
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    let git_dir = r.git(&["-C", w2.str(), "rev-parse", "--absolute-git-dir"]);
    let index = format!("{git_dir}/index");
    let envs = [("GIT_DIR", git_dir.as_str()), ("GIT_INDEX_FILE", &index)];
    let (code, out, err) = r.raw(&["abort"], &envs);
    assert_eq!(code, 0, "{out}{err}");
    assert!(!rebasing(&r, r.path()));
    assert_eq!(r.current_branch(), "feat-b");
}

#[test]
fn removed_worktree_blocks_continue_and_is_cleared_by_abort() {
    let r = conflicting();
    r.git(&["switch", "-q", "main"]);
    let w2 = Worktree::add(&r, &["feat-b"]);
    let (code, v) = r.gsmr_in(&w2.path, &["restack"]);
    assert_eq!(code, 2, "{v}");
    std::fs::remove_dir_all(&w2.path).unwrap();
    let (code, v) = r.gsmr(&["continue"]);
    assert_eq!(code, 1, "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains(w2.str()), "{message}");
    assert!(op_path(&r).exists());
    let v = r.gsmr_ok(&["abort"]);
    assert_eq!(names(&v["missing_worktrees"]), [w2.str()]);
    assert!(!op_path(&r).exists());
}

#[test]
fn op_of_0_2_4_is_continued_from_another_worktree() {
    let r = conflicting();
    let w2 = Worktree::add(&r, &["--detach", "main"]);
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    downgrade_op(&r);
    resolve(&r, &root(&r));
    let (code, v) = r.gsmr_in(&w2.path, &["continue"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(r.current_branch(), "feat-b");
}

#[test]
fn op_of_0_2_4_without_a_rebase_anywhere_is_kept() {
    let r = conflicting();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    downgrade_op(&r);
    r.git(&["rebase", "--abort"]);
    for command in ["continue", "abort"] {
        assert_eq!(r.gsmr_err(&[command]), "git_failed");
        assert!(op_path(&r).exists());
    }
}

#[test]
fn failed_rebase_abort_keeps_the_operation() {
    let r = conflicting();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    let lock = r.path().join(".git/index.lock");
    std::fs::write(&lock, "").unwrap();
    assert_eq!(r.gsmr_err(&["abort"]), "git_failed");
    assert!(op_path(&r).exists());
    std::fs::remove_file(lock).unwrap();
    r.gsmr_ok(&["abort"]);
}

/// main -> a (f) -> b (g), `a` amended; `b` is checked out in the returned worktree,
/// the repository is on `a`.
fn amended_with_child_elsewhere() -> (Repo, Worktree) {
    let r = Repo::new();
    r.git(&["switch", "-q", "-c", "a"]);
    r.write_commit("f", "a\n", "a");
    r.git(&["switch", "-q", "-c", "b"]);
    r.write_commit("g", "b\n", "b");
    r.gsmr_ok(&["track", "a", "--parent", "main"]);
    r.gsmr_ok(&["track", "b", "--parent", "a"]);
    r.git(&["switch", "-q", "a"]);
    let wb = Worktree::add(&r, &["b"]);
    r.amend("a2");
    (r, wb)
}

fn branch_of(r: &Repo, w: &Worktree) -> String {
    r.git(&["-C", w.str(), "branch", "--show-current"])
}

/// `restack` must refuse for `reason` and change nothing.
fn assert_refused(r: &Repo, w: &Worktree, reason: &str) {
    let (b, state) = (r.rev("b"), r.state_json());
    let (code, v) = r.gsmr(&["restack"]);
    assert_eq!(code, 1, "{v}");
    assert_eq!(v["error"]["code"], "branch_in_other_worktree", "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    for part in ["`b`", w.str(), reason] {
        assert!(message.contains(part), "{message}");
    }
    assert_eq!((r.rev("b"), r.state_json()), (b, state));
    assert!(!op_path(r).exists());
}

#[test]
fn branch_in_a_clean_worktree_is_rebased_there() {
    let (r, wb) = amended_with_child_elsewhere();
    std::fs::write(wb.path.join("untracked"), "x").unwrap();
    let v = r.gsmr_ok(&["restack"]);
    assert_eq!(names(&v["rewritten"]), ["b"]);
    assert_eq!(v["rebased_in_worktrees"][0]["branch"], "b");
    assert_eq!(v["rebased_in_worktrees"][0]["worktree"], wb.str());
    assert_eq!(r.rev("b~1"), r.rev("a"));
    assert_eq!(branch_of(&r, &wb), "b");
    assert!(
        r.git(&["-C", wb.str(), "status", "--porcelain", "-uno"])
            .is_empty()
    );
    assert_eq!(r.current_branch(), "a");
    let v = r.gsmr_ok(&["restack"]);
    assert_eq!(v["rebased_in_worktrees"], Value::Array(vec![]));
}

#[test]
fn text_output_lists_the_other_worktree() {
    let (r, wb) = amended_with_child_elsewhere();
    let (code, out, _) = r.text(&["restack"]);
    assert_eq!(code, 0);
    let line = format!("rebased `b` in worktree {}", wb.str());
    assert!(out.contains(&line), "{out}");
}

#[test]
fn dirty_worktree_elsewhere_is_refused() {
    let (r, wb) = amended_with_child_elsewhere();
    std::fs::write(wb.path.join("g"), "dirty\n").unwrap();
    assert_refused(&r, &wb, "uncommitted changes");
}

#[test]
fn worktree_in_the_middle_of_a_rebase_is_refused() {
    let (r, wb) = amended_with_child_elsewhere();
    // stops after the rebase has detached HEAD
    let out = std::process::Command::new("git")
        .args(["-C", wb.str(), "rebase", "--exec", "false", "HEAD~1"])
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(rebasing(&r, &wb.path));
    assert_refused(&r, &wb, "a rebase is in progress");
}

#[test]
fn removed_worktree_elsewhere_suggests_prune() {
    let (r, wb) = amended_with_child_elsewhere();
    std::fs::remove_dir_all(&wb.path).unwrap();
    assert_refused(&r, &wb, "gone");
    let (_, v) = r.gsmr(&["restack"]);
    let hint = v["error"]["hint"].as_str().unwrap();
    assert!(hint.contains("git worktree prune"), "{hint}");
    r.git(&["worktree", "prune"]);
    r.gsmr_ok(&["restack"]);
}

/// The stack of `conflicting` with `feat-b` checked out in another worktree; the
/// repository is on `feat-a`.
fn conflicting_elsewhere() -> (Repo, Worktree) {
    let r = conflicting();
    r.git(&["switch", "-q", "feat-a"]);
    let w = Worktree::add(&r, &["feat-b"]);
    (r, w)
}

#[test]
fn conflict_in_another_worktree_is_continued_from_the_original_one() {
    let (r, w) = conflicting_elsewhere();
    let (code, v) = r.gsmr(&["restack"]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["worktree"], w.str());
    assert_eq!(names(&v["files"]), ["f"]);
    assert_eq!(v["commit"]["subject"], "b changes f");
    assert_eq!(r.current_branch(), "feat-a");
    let (_, v) = r.gsmr(&["sync"]);
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains(w.str()), "{message}");
    resolve(&r, w.str());
    let v = r.gsmr_ok(&["continue"]);
    assert_eq!(names(&v["rewritten"]), ["feat-b", "feat-c"]);
    assert_eq!(v["rebased_in_worktrees"][0]["worktree"], w.str());
    assert_eq!(branch_of(&r, &w), "feat-b");
    assert_eq!(r.current_branch(), "feat-a");
    assert_eq!(r.rev("feat-c~1"), r.rev("feat-b"));
}

#[test]
fn conflict_in_another_worktree_is_aborted() {
    let (r, w) = conflicting_elsewhere();
    let b = r.rev("feat-b");
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    r.gsmr_ok(&["abort"]);
    assert!(!rebasing(&r, &w.path));
    assert_eq!(branch_of(&r, &w), "feat-b");
    assert_eq!(r.rev("feat-b"), b);
}

#[test]
fn continue_checks_the_other_worktrees_before_changing_anything() {
    let r = conflicting();
    r.git(&["switch", "-q", "feat-a"]);
    let w = Worktree::add(&r, &["feat-c"]);
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    resolve(&r, &root(&r));
    std::fs::write(w.path.join("g"), "dirty\n").unwrap();
    assert_eq!(r.gsmr_err(&["continue"]), "branch_in_other_worktree");
    assert!(rebasing(&r, r.path()));
    assert!(op_path(&r).exists());
    r.git(&["-C", w.str(), "checkout", "-q", "g"]);
    let v = r.gsmr_ok(&["continue"]);
    assert_eq!(names(&v["rewritten"]), ["feat-b", "feat-c"]);
}

#[test]
fn sync_rebases_elsewhere_and_keeps_a_merged_branch_checked_out_there() {
    let r = Repo::new().with_glab().with_origin();
    r.git(&["switch", "-q", "-c", "a"]);
    r.write_commit("f", "a\n", "a");
    r.git(&["switch", "-q", "-c", "b"]);
    r.write_commit("g", "b\n", "b");
    r.git(&["push", "-q", "origin", "a", "b"]);
    r.gsmr_ok(&["track", "a", "--parent", "main"]);
    r.gsmr_ok(&["track", "b", "--parent", "a"]);
    fake_mr(&r, 1, "merged", "a", "main");
    fake_mr(&r, 2, "opened", "b", "main");
    let up = r.upstream();
    up.write_commit("f", "a\n", "a squashed");
    up.git(&["push", "-q", "origin", "main"]);
    r.git(&["switch", "-q", "main"]);
    let wa = Worktree::add(&r, &["a"]);
    let wb = Worktree::add(&r, &["b"]);

    let v = r.gsmr_ok(&["sync", "--all"]);
    assert_eq!(names(&v["merged"]), ["a"]);
    assert_eq!(v["not_deleted"][0]["branch"], "a");
    let reason = v["not_deleted"][0]["reason"].as_str().unwrap();
    assert!(reason.contains(wa.str()), "{reason}");
    assert_eq!(v["rebased_in_worktrees"][0]["worktree"], wb.str());
    assert_eq!(r.rev("b~1"), r.rev("origin/main"));
    assert_eq!(branch_of(&r, &wb), "b");
    assert_eq!(branch_of(&r, &wa), "a");
}
