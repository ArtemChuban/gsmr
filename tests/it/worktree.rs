//! Operations in repositories with several worktrees.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::common::Repo;
use crate::fixtures::{conflicting, names};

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
