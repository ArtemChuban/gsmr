use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::error::{Error, Result};

/// Thin wrapper over the `git` binary (overridable with `GSMR_GIT`).
pub struct Git {
    bin: OsString,
    /// Worktree the commands run in; `None` is the current directory.
    dir: Option<PathBuf>,
}

impl Git {
    pub fn new() -> Git {
        Git {
            bin: std::env::var_os("GSMR_GIT").unwrap_or_else(|| "git".into()),
            dir: None,
        }
    }

    /// The same git, run in another worktree of the repository.
    pub fn at(&self, worktree: &Path) -> Git {
        Git {
            bin: self.bin.clone(),
            dir: Some(worktree.to_path_buf()),
        }
    }

    pub fn output(&self, args: &[&str]) -> Result<Output> {
        let mut cmd = Command::new(&self.bin);
        if let Some(dir) = &self.dir {
            // a git hook sets these, and they would win over the directory
            cmd.current_dir(dir)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE");
        }
        cmd.args(args)
            .env("LC_ALL", "C")
            // never open an editor (rebase --continue, commit messages)
            .env("GIT_EDITOR", "true")
            .env("GIT_SEQUENCE_EDITOR", "true")
            .output()
            .map_err(|e| Error::GitFailed(format!("cannot run git: {e}")))
    }

    /// Trimmed stdout; any non-zero exit is an error.
    pub fn run(&self, args: &[&str]) -> Result<String> {
        let out = self.output(args)?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            Err(Error::GitFailed(format!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            )))
        }
    }

    /// Trimmed stdout, or `None` on non-zero exit.
    pub fn try_run(&self, args: &[&str]) -> Result<Option<String>> {
        let out = self.output(args)?;
        Ok(out
            .status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string()))
    }

    pub fn succeeds(&self, args: &[&str]) -> Result<bool> {
        Ok(self.output(args)?.status.success())
    }

    /// `<git-common-dir>`, shared between worktrees. `None` outside a repository.
    pub fn common_dir(&self) -> Result<Option<PathBuf>> {
        Ok(self
            .try_run(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?
            .map(PathBuf::from))
    }

    /// Commit a ref points to, if it exists.
    pub fn rev_parse(&self, rev: &str) -> Result<Option<String>> {
        self.try_run(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ])
    }

    pub fn ref_exists(&self, full_ref: &str) -> Result<bool> {
        self.succeeds(&["show-ref", "--verify", "--quiet", full_ref])
    }

    pub fn current_branch(&self) -> Result<Option<String>> {
        self.try_run(&["symbolic-ref", "--short", "--quiet", "HEAD"])
    }

    /// Uncommitted changes to tracked files (untracked files do not count).
    pub fn is_dirty(&self) -> Result<bool> {
        Ok(!self
            .run(&["status", "--porcelain", "--untracked-files=no"])?
            .is_empty())
    }

    pub fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool> {
        self.succeeds(&["merge-base", "--is-ancestor", ancestor, descendant])
    }

    pub fn fork_point(&self, parent: &str, branch: &str) -> Result<Option<String>> {
        self.try_run(&["merge-base", "--fork-point", parent, branch])
    }

    pub fn merge_base(&self, a: &str, b: &str) -> Result<Option<String>> {
        self.try_run(&["merge-base", a, b])
    }

    /// Number of commits in `base..tip`.
    pub fn count_commits(&self, base: &str, tip: &str) -> Result<usize> {
        let n = self.run(&["rev-list", "--count", &format!("{base}..{tip}")])?;
        n.parse()
            .map_err(|_| Error::GitFailed(format!("unexpected rev-list output: {n}")))
    }

    /// Commits printed by `git rev-list <args>`.
    pub fn rev_list(&self, args: &[&str]) -> Result<Vec<String>> {
        let mut full = vec!["rev-list"];
        full.extend(args);
        Ok(self.run(&full)?.lines().map(str::to_string).collect())
    }

    /// `(remote, trunk)` from `refs/remotes/*/HEAD`, if set.
    pub fn remote_head(&self) -> Result<Option<(String, String)>> {
        let Some(head) = self.try_run(&[
            "symbolic-ref",
            "--short",
            "--quiet",
            "refs/remotes/origin/HEAD",
        ])?
        else {
            return Ok(None);
        };
        Ok(head
            .split_once('/')
            .map(|(r, b)| (r.to_string(), b.to_string())))
    }

    /// URL of the `origin` remote, if any.
    pub fn origin_url(&self) -> Result<Option<String>> {
        self.try_run(&["remote", "get-url", "origin"])
    }

    /// Absolute path of a file in the git directory of the worktree.
    pub fn git_path(&self, name: &str) -> Result<PathBuf> {
        self.run(&["rev-parse", "--path-format=absolute", "--git-path", name])
            .map(PathBuf::from)
    }

    /// The stopped or running rebase, if there is one (merge or apply backend):
    /// `Some(None)` when it does not say which branch it rebases.
    pub fn rebasing(&self) -> Result<Option<Option<String>>> {
        for dir in ["rebase-merge", "rebase-apply"] {
            let path = self.git_path(dir)?;
            if path.exists() {
                let head = std::fs::read_to_string(path.join("head-name")).ok();
                return Ok(Some(head.and_then(|h| {
                    h.trim().strip_prefix("refs/heads/").map(str::to_string)
                })));
            }
        }
        Ok(None)
    }

    pub fn rebase_in_progress(&self) -> Result<bool> {
        Ok(self.rebasing()?.is_some())
    }

    /// All worktrees, including the ones whose directory is gone.
    pub fn worktrees(&self) -> Result<Vec<Worktree>> {
        let common = self
            .common_dir()?
            .ok_or_else(|| Error::GitFailed("not inside a git repository".into()))?;
        let here = self.run(&["rev-parse", "--absolute-git-dir"])?;
        let here = canonical(Path::new(&here));
        // `<common>/worktrees/<id>/gitdir` points to `<path>/.git` of a linked worktree
        let linked: Vec<(PathBuf, PathBuf)> = std::fs::read_dir(common.join("worktrees"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let git_dir = entry.path();
                let link = std::fs::read_to_string(git_dir.join("gitdir")).ok()?;
                let path = git_dir.join(link.trim_end()).parent()?.to_path_buf();
                Some((canonical(&path), git_dir))
            })
            .collect();

        let mut out: Vec<Worktree> = Vec::new();
        for line in self.run(&["worktree", "list", "--porcelain"])?.lines() {
            if let Some(path) = line.strip_prefix("worktree ") {
                let path = PathBuf::from(path);
                // the first one is the main worktree
                let git_dir = if out.is_empty() {
                    Some(common.clone())
                } else {
                    let path = canonical(&path);
                    linked
                        .iter()
                        .find(|(p, _)| *p == path)
                        .map(|(_, d)| d.clone())
                };
                out.push(Worktree {
                    current: git_dir.as_deref().is_some_and(|d| canonical(d) == here),
                    path,
                    git_dir,
                    branch: None,
                });
            } else if let Some(branch) = line.strip_prefix("branch refs/heads/")
                && let Some(worktree) = out.last_mut()
            {
                worktree.branch = Some(branch.to_string());
            }
        }
        for worktree in &mut out {
            if let Some(branch) = worktree.git_dir.as_deref().and_then(detached_from) {
                worktree.branch = Some(branch);
            }
        }
        Ok(out)
    }

    /// Commits a ref pointed to over time, newest first.
    pub fn reflog(&self, full_ref: &str) -> Result<Vec<String>> {
        Ok(self
            .try_run(&["reflog", "show", "--format=%H", full_ref])?
            .map(|s| s.lines().map(str::to_string).collect())
            .unwrap_or_default())
    }

    /// Files with unresolved conflicts.
    pub fn conflicted_files(&self) -> Result<Vec<String>> {
        Ok(self
            .run(&["diff", "--name-only", "--diff-filter=U"])?
            .lines()
            .map(str::to_string)
            .collect())
    }

    /// Root of the current worktree.
    pub fn toplevel(&self) -> Result<PathBuf> {
        self.run(&["rev-parse", "--show-toplevel"])
            .map(PathBuf::from)
    }
}

pub struct Worktree {
    pub path: PathBuf,
    git_dir: Option<PathBuf>,
    /// Branch checked out, or being rebased or bisected there (git then reports the
    /// worktree as detached).
    pub branch: Option<String>,
    /// The worktree the commands run in.
    pub current: bool,
}

impl Worktree {
    /// False if the directory is gone.
    pub fn exists(&self) -> bool {
        self.path.join(".git").exists()
    }

    /// What is unfinished there, if anything.
    pub fn unfinished(&self) -> Option<&'static str> {
        let dir = self.git_dir.as_deref()?;
        [
            ("rebase-merge", "a rebase"),
            ("rebase-apply", "a rebase"),
            ("MERGE_HEAD", "a merge"),
            ("CHERRY_PICK_HEAD", "a cherry-pick"),
            ("REVERT_HEAD", "a revert"),
            ("sequencer", "a cherry-pick or revert"),
            ("BISECT_LOG", "a bisect"),
        ]
        .into_iter()
        .find(|(file, _)| dir.join(file).exists())
        .map(|(_, what)| what)
    }
}

/// The branch of a rebase or bisect in the worktree of `git_dir`.
fn detached_from(git_dir: &Path) -> Option<String> {
    [
        "rebase-merge/head-name",
        "rebase-apply/head-name",
        "BISECT_START",
    ]
    .into_iter()
    .find_map(|file| std::fs::read_to_string(git_dir.join(file)).ok())
    .map(|s| {
        let s = s.trim();
        s.strip_prefix("refs/heads/").unwrap_or(s).to_string()
    })
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
