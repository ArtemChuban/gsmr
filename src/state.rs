use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::git::Git;

const VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Branch {
    pub parent: String,
    pub base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mr: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct State {
    pub version: u32,
    pub trunk: String,
    pub remote: String,
    pub branches: BTreeMap<String, Branch>,
}

impl State {
    /// Fresh state for a repository that has none yet.
    pub fn detect(git: &Git) -> Result<State> {
        let (remote, trunk) = match git.remote_head()? {
            Some(rt) => rt,
            None => {
                let trunk = ["main", "master"]
                    .into_iter()
                    .find(|b| git.ref_exists(&format!("refs/heads/{b}")).unwrap_or(false))
                    .ok_or(Error::TrunkUnknown)?;
                ("origin".to_string(), trunk.to_string())
            }
        };
        Ok(State {
            version: VERSION,
            trunk,
            remote,
            branches: BTreeMap::new(),
        })
    }

    /// Full ref of a branch: the local head, or for the trunk the remote-tracking ref.
    pub fn branch_ref(&self, git: &Git, name: &str) -> Result<Option<String>> {
        let local = format!("refs/heads/{name}");
        if git.ref_exists(&local)? {
            return Ok(Some(local));
        }
        if name == self.trunk {
            let remote = format!("refs/remotes/{}/{name}", self.remote);
            if git.ref_exists(&remote)? {
                return Ok(Some(remote));
            }
        }
        Ok(None)
    }
}

/// The branch whose rebase stopped on a conflict.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Current {
    pub branch: String,
    /// Parent branch name.
    pub onto: String,
    /// Parent commit the branch is being rebased onto (becomes the new base).
    pub onto_sha: String,
    /// Tip of the branch before the rebase started.
    pub old_tip: String,
    /// Worktree the rebase runs in (`None`: `op.json` of 0.2.4).
    #[serde(default)]
    pub worktree: Option<PathBuf>,
}

/// Extra data of an interrupted `sync` (`restack` only fills `scope`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncData {
    /// `(merged branch, nearest surviving parent)`: already untracked, the git
    /// branches are deleted at the end.
    pub merged: Vec<(String, String)>,
    /// `(branch, new parent)` pairs: children of merged branches.
    pub reparented: Vec<(String, String)>,
    /// The local trunk branch was fast-forwarded to the remote one.
    #[serde(default)]
    pub trunk_updated: bool,
    /// `(old, new)`: the remote default branch was renamed and the stored trunk followed it.
    #[serde(default)]
    pub trunk_changed: Option<(String, String)>,
    /// Commit the local trunk branch still has to be fast-forwarded to.
    #[serde(default)]
    pub trunk_tip: Option<String>,
    /// Problems found before the rebase, reported at the end.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// Branches that take part in the operation: `sync` retargets their MRs, and
    /// the ones that differ from the remote are pushed.
    pub scope: Vec<String>,
}

/// `op.json`: the journal of an unfinished operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Op {
    pub operation: String,
    /// Branch the user was on when the operation started (None: detached HEAD).
    pub original: Option<String>,
    pub original_sha: String,
    /// Worktree the operation was started in, where `original` is restored
    /// (`None`: `op.json` of 0.2.4).
    #[serde(default)]
    pub worktree: Option<PathBuf>,
    pub current: Option<Current>,
    /// Branches still to be aligned, in order.
    pub queue: Vec<String>,
    pub rewritten: Vec<String>,
    pub updated: Vec<String>,
    /// Push the rewritten branches once the operation finishes (`restack --push`).
    #[serde(default)]
    pub push: bool,
    #[serde(default)]
    pub sync: SyncData,
    /// `(branch, worktree)` rebased outside the worktree of the operation.
    #[serde(default)]
    pub elsewhere: Vec<(String, PathBuf)>,
    /// False once the operation has stopped on a conflict. True while it runs, so
    /// finding it in `op.json` without a lock holder means it was interrupted.
    #[serde(default)]
    pub running: bool,
}

/// On-disk location of gsmr data: `<git-common-dir>/gsmr`.
#[derive(Clone)]
pub struct Store {
    dir: PathBuf,
}

/// The OS lock on `<dir>/lock`; the kernel releases it when the process ends.
pub struct Lock {
    _file: fs::File,
}

fn io_err(what: &str, e: std::io::Error) -> Error {
    Error::State(format!("{what}: {e}"))
}

impl Store {
    pub fn new(common_dir: PathBuf) -> Store {
        Store {
            dir: common_dir.join("gsmr"),
        }
    }

    fn state_path(&self) -> PathBuf {
        self.dir.join("state.json")
    }

    pub fn op_path(&self) -> PathBuf {
        self.dir.join("op.json")
    }

    /// The unfinished operation, if any: its kind (`restack`, `sync`) and the
    /// worktree it has to be resolved in.
    pub fn operation(&self) -> Option<String> {
        let raw = fs::read_to_string(self.op_path()).ok()?;
        let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
        let name = v["operation"].as_str().unwrap_or("unknown");
        let path = v["current"]["worktree"]
            .as_str()
            .or_else(|| v["worktree"].as_str());
        Some(match path {
            Some(p) => format!("{name} in {p}"),
            None => name.to_string(),
        })
    }

    pub fn load_op(&self) -> Result<Option<Op>> {
        match fs::read_to_string(self.op_path()) {
            Ok(raw) => serde_json::from_str(&raw)
                .map(Some)
                .map_err(|e| Error::State(format!("{} is corrupt: {e}", self.op_path().display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_err("cannot read op", e)),
        }
    }

    pub fn save_op(&self, op: &Op) -> Result<()> {
        fs::create_dir_all(&self.dir).map_err(|e| io_err("cannot create gsmr dir", e))?;
        let tmp = self.dir.join("op.json.tmp");
        // fails only for a worktree path that is not UTF-8
        let body = serde_json::to_string_pretty(op)
            .map_err(|e| Error::State(format!("cannot save op: {e}")))?;
        fs::write(&tmp, body + "\n").map_err(|e| io_err("cannot write op", e))?;
        fs::rename(&tmp, self.op_path()).map_err(|e| io_err("cannot replace op", e))
    }

    pub fn clear_op(&self) -> Result<()> {
        match fs::remove_file(self.op_path()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_err("cannot remove op", e)),
        }
    }

    /// The file is never removed: a process could lock the removed one while another
    /// creates and locks a new one. (`state.lock` of older versions is ignored.)
    pub fn lock(&self) -> Result<Lock> {
        fs::create_dir_all(&self.dir).map_err(|e| io_err("cannot create gsmr dir", e))?;
        let path = self.dir.join("lock");
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| io_err("cannot create lock", e))?;
        // not `file.try_lock()`: that is std's, newer than the MSRV
        fs4::FileExt::try_lock(&file).map_err(|e| match e {
            fs4::TryLockError::WouldBlock => {
                Error::State(format!("another gsmr process holds {}", path.display()))
            }
            fs4::TryLockError::Error(e) => io_err("cannot lock", e),
        })?;
        Ok(Lock { _file: file })
    }

    pub fn load(&self, git: &Git) -> Result<State> {
        let path = self.state_path();
        match fs::read_to_string(&path) {
            Ok(raw) => {
                let st: State = serde_json::from_str(&raw)
                    .map_err(|e| Error::State(format!("{} is corrupt: {e}", path.display())))?;
                if st.version != VERSION {
                    return Err(Error::State(format!(
                        "unsupported state version {}",
                        st.version
                    )));
                }
                Ok(st)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::detect(git),
            Err(e) => Err(io_err("cannot read state", e)),
        }
    }

    /// Atomic write: temp file + rename.
    pub fn save(&self, st: &State) -> Result<()> {
        fs::create_dir_all(&self.dir).map_err(|e| io_err("cannot create gsmr dir", e))?;
        let tmp = self.dir.join("state.json.tmp");
        let body = serde_json::to_string_pretty(st).expect("state serializes");
        let mut f = fs::File::create(&tmp).map_err(|e| io_err("cannot write state", e))?;
        f.write_all(body.as_bytes())
            .and_then(|_| f.write_all(b"\n"))
            .and_then(|_| f.sync_all())
            .map_err(|e| io_err("cannot write state", e))?;
        fs::rename(&tmp, self.state_path()).map_err(|e| io_err("cannot replace state", e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let d = tempfile::tempdir().unwrap();
        let s = Store::new(d.path().to_path_buf());
        (d, s)
    }

    fn state() -> State {
        let mut branches = BTreeMap::new();
        branches.insert(
            "a".to_string(),
            Branch {
                parent: "main".into(),
                base: "abc".into(),
                mr: Some(7),
            },
        );
        branches.insert(
            "b".to_string(),
            Branch {
                parent: "a".into(),
                base: "def".into(),
                mr: None,
            },
        );
        State {
            version: VERSION,
            trunk: "main".into(),
            remote: "origin".into(),
            branches,
        }
    }

    fn op() -> Op {
        Op {
            operation: "restack".into(),
            original: Some("a".into()),
            original_sha: "1".into(),
            current: Some(Current {
                branch: "b".into(),
                onto: "a".into(),
                onto_sha: "2".into(),
                old_tip: "3".into(),
                worktree: None,
            }),
            worktree: None,
            queue: vec!["c".into()],
            rewritten: vec!["x".into()],
            updated: vec!["y".into()],
            push: false,
            sync: SyncData {
                warnings: vec![],
                merged: vec![("m".into(), "main".into())],
                reparented: vec![("b".into(), "main".into())],
                trunk_updated: true,
                trunk_changed: None,
                trunk_tip: None,
                scope: vec!["b".into()],
            },
            elsewhere: vec![],
            running: false,
        }
    }

    #[test]
    fn mr_is_omitted_when_none() {
        let json = serde_json::to_string(&state().branches["b"]).unwrap();
        assert!(!json.contains("mr"), "{json}");
        let json = serde_json::to_string(&state().branches["a"]).unwrap();
        assert!(json.contains("\"mr\":7"), "{json}");
    }

    #[test]
    fn save_then_load_roundtrip() {
        let (_d, s) = store();
        s.save(&state()).unwrap();
        // load only needs git when the file is missing
        let loaded = s.load(&Git::new()).unwrap();
        assert_eq!(loaded.trunk, "main");
        assert_eq!(loaded.remote, "origin");
        assert_eq!(loaded.branches["a"].mr, Some(7));
        assert_eq!(loaded.branches["b"].parent, "a");
        // temp file is gone, file ends with a newline
        let raw = fs::read_to_string(s.state_path()).unwrap();
        assert!(raw.ends_with('\n'));
        assert!(!s.dir.join("state.json.tmp").exists());
    }

    #[test]
    fn save_overwrites_previous_state() {
        let (_d, s) = store();
        let mut st = state();
        s.save(&st).unwrap();
        st.branches.remove("b");
        s.save(&st).unwrap();
        assert_eq!(s.load(&Git::new()).unwrap().branches.len(), 1);
    }

    #[test]
    fn corrupt_state_is_a_state_error() {
        let (_d, s) = store();
        fs::create_dir_all(&s.dir).unwrap();
        fs::write(s.state_path(), "{not json").unwrap();
        let e = s.load(&Git::new()).unwrap_err();
        assert_eq!(e.code(), "state_error");
        assert!(e.to_string().contains("corrupt"), "{e}");
    }

    #[test]
    fn unsupported_version_is_rejected() {
        let (_d, s) = store();
        let mut st = state();
        st.version = 99;
        s.save(&st).unwrap();
        let e = s.load(&Git::new()).unwrap_err();
        assert_eq!(e.code(), "state_error");
        assert!(e.to_string().contains("version 99"), "{e}");
    }

    #[test]
    fn op_roundtrip_and_clear() {
        let (_d, s) = store();
        assert!(s.load_op().unwrap().is_none());
        assert_eq!(s.operation(), None);
        s.save_op(&op()).unwrap();
        assert_eq!(s.operation().as_deref(), Some("restack"));
        let o = s.load_op().unwrap().unwrap();
        assert_eq!(o.queue, ["c"]);
        assert_eq!(o.current.unwrap().old_tip, "3");
        assert_eq!(o.sync.merged, [("m".to_string(), "main".to_string())]);
        assert!(o.sync.trunk_updated);
        s.clear_op().unwrap();
        assert!(s.load_op().unwrap().is_none());
        // clearing twice is fine
        s.clear_op().unwrap();
    }

    #[test]
    fn op_without_sync_section_uses_defaults() {
        let (_d, s) = store();
        fs::create_dir_all(&s.dir).unwrap();
        fs::write(
            s.op_path(),
            r#"{"operation":"restack","original":null,"original_sha":"1","current":null,
                "queue":[],"rewritten":[],"updated":[]}"#,
        )
        .unwrap();
        let o = s.load_op().unwrap().unwrap();
        assert!(o.original.is_none());
        assert!(o.sync.merged.is_empty() && !o.sync.trunk_updated);
    }

    #[test]
    fn corrupt_op_is_an_error_but_operation_still_reports() {
        let (_d, s) = store();
        fs::create_dir_all(&s.dir).unwrap();
        fs::write(s.op_path(), "garbage").unwrap();
        assert_eq!(s.load_op().unwrap_err().code(), "state_error");
        // unparsable op.json: no operation name known
        assert_eq!(s.operation(), None);
    }

    #[test]
    fn operation_without_name_is_unknown() {
        let (_d, s) = store();
        fs::create_dir_all(&s.dir).unwrap();
        fs::write(s.op_path(), "{}").unwrap();
        assert_eq!(s.operation().as_deref(), Some("unknown"));
    }

    #[test]
    fn lock_is_exclusive_and_released_on_drop() {
        let (_d, s) = store();
        let l = s.lock().unwrap();
        let e = s.lock().err().expect("second lock must fail");
        assert_eq!(e.code(), "state_error");
        assert!(e.to_string().contains("another gsmr process"), "{e}");
        drop(l);
        let _l2 = s.lock().unwrap();
    }

    #[test]
    fn lock_creates_missing_dir() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::new(d.path().join("deep").join("er"));
        let _l = s.lock().unwrap();
        assert!(d.path().join("deep/er/gsmr/lock").exists());
    }
}
