#![allow(dead_code)]
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use tempfile::TempDir;

pub struct Repo {
    pub dir: TempDir,
    envs: std::cell::RefCell<Vec<(String, String)>>,
    fake: Option<TempDir>,
    origin: Option<TempDir>,
}

impl Repo {
    /// Repository with one commit on `main`.
    pub fn new() -> Repo {
        let repo = Repo {
            dir: tempfile::tempdir().unwrap(),
            envs: Default::default(),
            fake: None,
            origin: None,
        };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.commit("initial");
        repo
    }

    /// Installs a fake `glab` (via `GSMR_GLAB`). It serves `list_<source branch>.json`
    /// for `mr list`, `view_<iid>.json` for `mr view` and logs every call to `calls.log`.
    pub fn with_glab(mut self) -> Repo {
        let fake = tempfile::tempdir().unwrap();
        let script = fake.path().join("glab");
        std::fs::write(
            &script,
            r#"#!/bin/sh
d="$(dirname "$0")"
echo "$*" >> "$d/calls.log"
if [ "$1" = api ]; then
  if [ -f "$d/graphql.json" ]; then cat "$d/graphql.json"; exit 0; else echo "graphql failed" >&2; exit 1; fi
fi
[ "$1" = mr ] || exit 1
case "$2" in
  list)
    while [ $# -gt 0 ]; do [ "$1" = --source-branch ] && b="$2"; shift; done
    f="$d/list_$(echo "$b" | tr / _).json"
    if [ -f "$f" ]; then cat "$f"; else echo '[]'; fi ;;
  view)
    f="$d/view_$3.json"
    if [ -f "$f" ]; then cat "$f"; else echo "404 not found" >&2; exit 1; fi ;;
  update) exit 0 ;;
  *) exit 1 ;;
esac
"#,
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        self.envs
            .borrow_mut()
            .push(("GSMR_GLAB".into(), script.to_string_lossy().into()));
        self.fake = Some(fake);
        self
    }

    /// Adds a bare `origin` with `main` pushed and `origin/HEAD` set.
    pub fn with_origin(mut self) -> Repo {
        let origin = tempfile::tempdir().unwrap();
        let path = origin.path().to_string_lossy().to_string();
        let init = Command::new("git")
            .args(["init", "-q", "--bare", "-b", "main", &path])
            .output()
            .unwrap();
        assert!(init.status.success());
        self.git(&["remote", "add", "origin", &path]);
        self.git(&["push", "-q", "origin", "main"]);
        self.git(&["fetch", "-q", "origin"]);
        self.git(&["remote", "set-head", "origin", "main"]);
        self.origin = Some(origin);
        self
    }

    /// A second clone of `origin`, standing for someone else's work.
    pub fn upstream(&self) -> Upstream {
        let dir = tempfile::tempdir().unwrap();
        let origin = self.origin.as_ref().expect("with_origin").path();
        let out = Command::new("git")
            .args(["clone", "-q"])
            .arg(origin)
            .arg(dir.path())
            .output()
            .unwrap();
        assert!(out.status.success());
        Upstream(dir)
    }

    /// Path of the fake `glab` script.
    pub fn glab_path(&self) -> String {
        self.fake_dir().join("glab").to_string_lossy().to_string()
    }

    fn fake_dir(&self) -> &Path {
        self.fake.as_ref().expect("with_glab").path()
    }

    pub fn fake_mr_list(&self, branch: &str, json: &str) {
        std::fs::write(
            self.fake_dir()
                .join(format!("list_{}.json", branch.replace('/', "_"))),
            json,
        )
        .unwrap();
    }

    /// Reply of the fake `glab api graphql`; without it that call fails.
    pub fn fake_graphql(&self, json: &str) {
        std::fs::write(self.fake_dir().join("graphql.json"), json).unwrap();
    }

    pub fn fake_mr_view(&self, iid: u32, json: &str) {
        std::fs::write(self.fake_dir().join(format!("view_{iid}.json")), json).unwrap();
    }

    pub fn glab_calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.fake_dir().join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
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
        self.gsmr_in(self.path(), args)
    }

    /// Like `gsmr`, run from `dir` (e.g. another worktree).
    pub fn gsmr_in(&self, dir: &Path, args: &[&str]) -> (i32, Value) {
        let out = Command::new(env!("CARGO_BIN_EXE_gsmr"))
            .args(args)
            .arg("--json")
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .envs(self.envs.borrow().iter().map(|(k, v)| (k, v)))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let v = serde_json::from_str(&text).unwrap_or_else(|e| panic!("bad json {text:?}: {e}"));
        (out.status.code().unwrap(), v)
    }

    /// Runs gsmr without --json: (exit code, stdout, stderr).
    pub fn text(&self, args: &[&str]) -> (i32, String, String) {
        self.raw(args, &[])
    }

    /// Runs gsmr that is expected to be killed before it exits.
    pub fn killed(&self, args: &[&str], envs: &[(&str, &str)]) {
        let out = Command::new(env!("CARGO_BIN_EXE_gsmr"))
            .args(args)
            .current_dir(self.path())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .envs(self.envs.borrow().iter().map(|(k, v)| (k, v)))
            .envs(envs.iter().copied())
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            None,
            "gsmr {args:?} was not killed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Holds the gsmr lock the way another process would.
    pub fn hold_lock(&self) -> std::fs::File {
        let file = std::fs::File::create(self.path().join(".git/gsmr/lock")).unwrap();
        fs4::FileExt::try_lock(&file).unwrap();
        file
    }

    /// Like `text` with extra environment variables.
    pub fn raw(&self, args: &[&str], envs: &[(&str, &str)]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_gsmr"))
            .args(args)
            .current_dir(self.path())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .envs(self.envs.borrow().iter().map(|(k, v)| (k, v)))
            .envs(envs.iter().copied())
            .output()
            .unwrap();
        (
            out.status.code().unwrap(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    }

    pub fn state_path(&self) -> std::path::PathBuf {
        self.path().join(".git/gsmr/state.json")
    }

    pub fn state_json(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.state_path()).unwrap()).unwrap()
    }

    pub fn current_branch(&self) -> String {
        self.git(&["branch", "--show-current"])
    }

    pub fn gsmr_code(&self, args: &[&str]) -> i32 {
        self.gsmr(args).0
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

pub struct Upstream(TempDir);

impl Upstream {
    pub fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(self.0.path())
            .env("GIT_AUTHOR_NAME", "u")
            .env("GIT_AUTHOR_EMAIL", "u@u")
            .env("GIT_COMMITTER_NAME", "u")
            .env("GIT_COMMITTER_EMAIL", "u@u")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "upstream git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    pub fn write_commit(&self, file: &str, content: &str, msg: &str) {
        std::fs::write(self.0.path().join(file), content).unwrap();
        self.git(&["add", file]);
        self.git(&["commit", "-q", "-m", msg]);
    }
}
