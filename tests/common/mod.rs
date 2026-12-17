#![allow(dead_code)]
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use tempfile::TempDir;

pub struct Repo {
    pub dir: TempDir,
}

impl Repo {
    /// Repository with one commit on `main`.
    pub fn new() -> Repo {
        let repo = Repo {
            dir: tempfile::tempdir().unwrap(),
        };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.commit("initial");
        repo
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(self.path())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Empty commit on the current branch.
    pub fn commit(&self, msg: &str) {
        self.git(&["commit", "-q", "--allow-empty", "-m", msg]);
    }

    /// Writes `content` to `file` and commits it on the current branch.
    pub fn write_commit(&self, file: &str, content: &str, msg: &str) {
        std::fs::write(self.path().join(file), content).unwrap();
        self.git(&["add", file]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    pub fn amend(&self, msg: &str) {
        self.git(&["commit", "-q", "--amend", "--allow-empty", "-m", msg]);
    }

    /// Creates a branch from the current HEAD, switches to it and adds `n` commits.
    pub fn branch(&self, name: &str, n: usize) {
        self.git(&["switch", "-q", "-c", name]);
        for i in 0..n {
            self.commit(&format!("{name} {i}"));
        }
    }

    pub fn rev(&self, r: &str) -> String {
        self.git(&["rev-parse", r])
    }

    /// Runs gsmr with --json, returns (exit code, parsed stdout).
    pub fn gsmr(&self, args: &[&str]) -> (i32, Value) {
        let out = Command::new(env!("CARGO_BIN_EXE_gsmr"))
            .args(args)
            .arg("--json")
            .current_dir(self.path())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let v = serde_json::from_str(&text).unwrap_or_else(|e| panic!("bad json {text:?}: {e}"));
        (out.status.code().unwrap(), v)
    }

    pub fn gsmr_ok(&self, args: &[&str]) -> Value {
        let (code, v) = self.gsmr(args);
        assert_eq!(code, 0, "gsmr {args:?} failed: {v}");
        v
    }

    pub fn gsmr_err(&self, args: &[&str]) -> String {
        let (code, v) = self.gsmr(args);
        assert_eq!(code, 1, "gsmr {args:?} should fail: {v}");
        assert_eq!(v["ok"], false);
        v["error"]["code"].as_str().unwrap().to_string()
    }
}
