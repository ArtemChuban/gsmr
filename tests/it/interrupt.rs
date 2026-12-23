//! Operations interrupted at any point: the lock, the journal, `continue` and `abort`.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::common::Repo;
use crate::fixtures::{fake_mr, names};

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A `GSMR_GIT` stand-in that runs `body` when the arguments match the shell pattern.
/// `$GIT` is the real git, `$PPID` is gsmr.
struct FakeGit {
    _dir: tempfile::TempDir,
    path: String,
}

impl FakeGit {
    fn new(pattern: &str, body: &str) -> FakeGit {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("git");
        script(
            &path,
            &format!("GIT=git\ncase \"$*\" in {pattern}) {body} ;; esac\nexec git \"$@\""),
        );
        FakeGit {
            path: path.display().to_string(),
            _dir: dir,
        }
    }

    fn env(&self) -> [(&str, &str); 1] {
        [("GSMR_GIT", &self.path)]
    }
}

#[derive(Debug, Clone, Copy)]
enum Point {
    /// `op.json` names the branch, git has not started.
    Before,
    /// The rebase is stopped in the middle, as `git` and `gsmr` were killed.
    During,
    /// The rebase is done, `state.json` does not know.
    After,
}

const POINTS: [Point; 3] = [Point::Before, Point::During, Point::After];

/// Runs `args` and kills gsmr at `point` of the rebase of `branch`.
fn interrupt(r: &Repo, args: &[&str], point: Point, branch: &str) {
    let pattern = format!("*rebase\\ --onto*\\ {branch}");
    match point {
        Point::Before => {
            let git = FakeGit::new(&pattern, "kill -9 $PPID; exit 1");
            r.killed(args, &git.env());
        }
        Point::After => {
            let git = FakeGit::new(&pattern, "$GIT \"$@\"; kill -9 $PPID; exit 0");
            r.killed(args, &git.env());
        }
        Point::During => {
            // the first checkout of the rebase of `branch` kills git and gsmr
            let hook = r.path().join(".git/hooks/post-checkout");
            std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
            script(
                &hook,
                &format!(
                    "head=$(git rev-parse --git-path rebase-merge/head-name)\n\
                     [ \"$(cat \"$head\" 2>/dev/null)\" = refs/heads/{branch} ] || exit 0\n\
                     rm \"$0\"\n\
                     kill -9 $(awk '/^PPid:/ {{print $2}}' /proc/$PPID/status) $PPID"
                ),
            );
            r.killed(args, &[]);
            assert!(!hook.exists(), "the hook did not run");
        }
    }
    assert!(op_path(r).exists(), "{point:?}: no journal");
}

fn op_path(r: &Repo) -> PathBuf {
    r.path().join(".git/gsmr/op.json")
}

fn assert_no_rebase(r: &Repo) {
    assert!(!r.path().join(".git/rebase-merge").exists());
    assert!(!r.path().join(".git/rebase-apply").exists());
}

/// main -> a (f) -> b (g), `main` has a new commit; on b.
fn moved_trunk() -> Repo {
    let r = Repo::new();
    r.git(&["switch", "-q", "-c", "a"]);
    r.write_commit("f", "a\n", "a");
    r.git(&["switch", "-q", "-c", "b"]);
    r.write_commit("g", "b\n", "b");
    r.gsmr_ok(&["track", "a", "--parent", "main"]);
    r.gsmr_ok(&["track", "b", "--parent", "a"]);
    r.git(&["switch", "-q", "main"]);
    r.write_commit("m", "1\n", "main moved");
    r.git(&["switch", "-q", "b"]);
    r
}

fn assert_aligned(r: &Repo) {
    assert_eq!(r.rev("a~1"), r.rev("main"));
    assert_eq!(r.rev("b~1"), r.rev("a"));
    assert_eq!(r.git(&["rev-list", "--count", "main..b"]), "2");
    assert_eq!(r.state_json()["branches"]["a"]["base"], r.rev("main"));
    assert_eq!(r.state_json()["branches"]["b"]["base"], r.rev("a"));
    assert_eq!(r.current_branch(), "b");
    assert!(!op_path(r).exists());
    assert_no_rebase(r);
}

#[test]
fn continue_after_interruption_at_any_point() {
    for branch in ["a", "b"] {
        for point in POINTS {
            let r = moved_trunk();
            interrupt(&r, &["restack"], point, branch);
            assert_eq!(r.gsmr_err(&["restack"]), "operation_in_progress");
            let v = r.gsmr_ok(&["continue"]);
            assert_eq!(names(&v["rewritten"]), ["a", "b"], "{point:?} {branch}");
            assert_aligned(&r);
        }
    }
}

#[test]
fn abort_after_interruption_at_any_point() {
    for point in POINTS {
        let r = moved_trunk();
        let b = r.rev("b");
        interrupt(&r, &["restack"], point, "b");
        r.gsmr_ok(&["abort"]);
        assert_eq!(r.current_branch(), "b", "{point:?}");
        assert!(!op_path(&r).exists());
        assert_no_rebase(&r);
        // `a` was done and stays so; `b` is either done or untouched
        assert_eq!(r.rev("a~1"), r.rev("main"));
        assert_eq!(r.state_json()["branches"]["a"]["base"], r.rev("main"));
        if !matches!(point, Point::After) {
            assert_eq!(r.rev("b"), b, "{point:?}");
        }
        r.gsmr_ok(&["restack"]);
        assert_aligned(&r);
    }
}

#[test]
fn interrupted_continue_can_be_continued() {
    let r = moved_trunk();
    interrupt(&r, &["restack"], Point::Before, "a");
    interrupt(&r, &["continue"], Point::After, "b");
    r.gsmr_ok(&["continue"]);
    assert_aligned(&r);
}

#[test]
fn error_after_interruption_keeps_the_operation() {
    let r = moved_trunk();
    interrupt(&r, &["restack"], Point::Before, "a");
    // e.g. a git process of the killed run still holds a lock
    let git = FakeGit::new("*rebase\\ --onto*", "echo locked >&2; exit 128");
    let (code, out, err) = r.raw(&["continue"], &git.env());
    assert_eq!(code, 1, "{out}{err}");
    assert!(op_path(&r).exists());
    r.gsmr_ok(&["continue"]);
    assert_aligned(&r);
}

#[test]
fn failed_rebase_abort_keeps_the_operation() {
    let r = moved_trunk();
    interrupt(&r, &["restack"], Point::During, "b");
    let git = FakeGit::new("rebase\\ --abort", "echo nope >&2; exit 128");
    let (code, out, err) = r.raw(&["abort"], &git.env());
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("nope"), "{err}");
    assert!(op_path(&r).exists());
    r.gsmr_ok(&["abort"]);
    assert_no_rebase(&r);
}

#[test]
fn terminated_during_the_checkout_of_the_rebase_can_be_aborted() {
    let r = moved_trunk();
    let hook = r.path().join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    // only gsmr is terminated, git goes on and finishes the rebase of `a`
    script(
        &hook,
        "rm \"$0\"\n\
         git=$PPID\n\
         kill -TERM $(awk '/^PPid:/ {print $2}' /proc/$git/status)",
    );
    r.killed(&["restack"], &[]);
    r.gsmr_ok(&["abort"]);
    assert!(!op_path(&r).exists());
    assert_no_rebase(&r);
}

#[test]
fn two_operations_do_not_run_at_once() {
    let r = moved_trunk();
    let dir = tempfile::tempdir().unwrap();
    let (started, release) = (dir.path().join("started"), dir.path().join("release"));
    let git = FakeGit::new(
        "*rebase\\ --onto*\\ a",
        &format!(
            "touch '{}'; while [ ! -e '{}' ]; do sleep 0.02; done",
            started.display(),
            release.display()
        ),
    );
    std::thread::scope(|scope| {
        let path = git.path.clone();
        let dir = r.path().to_path_buf();
        let first = scope.spawn(move || {
            std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
                .arg("restack")
                .current_dir(dir)
                .env("GSMR_GIT", path)
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap()
        });
        while !started.exists() && !first.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        for command in ["restack", "continue", "abort"] {
            let (code, v) = r.gsmr(&[command]);
            assert_eq!(code, 1, "{v}");
            assert_eq!(v["error"]["code"], "state_error", "{command}: {v}");
        }
        std::fs::write(&release, "").unwrap();
        assert!(first.join().unwrap().status.success());
    });
    assert_aligned(&r);
}

/// main -> a -> b, `a` merged upstream (squashed); on b.
fn merged_bottom() -> Repo {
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
    r
}

/// Points at which an interrupted `sync` must not forget the merged branch.
const SYNC_POINTS: [&str; 4] = [
    // `op.json` is written, the trunk and `state.json` are not
    "update-ref*",
    "*rebase\\ --onto*\\ b",
    // in the final steps, before the merged branch is deleted
    "show-ref*refs/heads/a",
    "branch\\ -D\\ a",
];

#[test]
fn interrupted_sync_still_deletes_the_merged_branch() {
    for pattern in SYNC_POINTS {
        let r = merged_bottom();
        let git = FakeGit::new(pattern, "kill -9 $PPID; exit 1");
        r.killed(&["sync"], &git.env());
        let v = r.gsmr_ok(&["continue"]);
        assert_eq!(names(&v["merged"]), ["a"], "{pattern}");
        assert_eq!(v["trunk_updated"], true, "{pattern}");
        assert!(r.git(&["branch", "--list", "a"]).is_empty(), "{pattern}");
        assert_eq!(r.rev("main"), r.rev("origin/main"));
        assert_eq!(r.rev("b~1"), r.rev("origin/main"));
        assert_eq!(r.state_json()["branches"]["b"]["parent"], "main");
        assert!(r.state_json()["branches"].get("a").is_none());
        assert_eq!(r.current_branch(), "b");
        assert!(!op_path(&r).exists());
    }
}

#[test]
fn interrupted_sync_can_be_aborted() {
    for pattern in &SYNC_POINTS[..2] {
        let r = merged_bottom();
        let b = r.rev("b");
        let git = FakeGit::new(pattern, "kill -9 $PPID; exit 1");
        r.killed(&["sync"], &git.env());
        let v = r.gsmr_ok(&["abort"]);
        assert_eq!(names(&v["merged_not_deleted"]), ["a"], "{pattern}");
        assert_eq!(r.rev("b"), b);
        assert_eq!(r.state_json()["branches"]["b"]["parent"], "main");
        assert!(r.state_json()["branches"].get("a").is_none());
        assert!(!op_path(&r).exists());
        assert_no_rebase(&r);
    }
}
