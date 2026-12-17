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
}

/// Extra data of an interrupted `sync`.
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
    /// Branches that take part in the sync (their MRs get retargeted).
    pub scope: Vec<String>,
}

/// `op.json`: an operation interrupted by a conflict.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Op {
    pub operation: String,
    /// Branch the user was on when the operation started (None: detached HEAD).
    pub original: Option<String>,
    pub original_sha: String,
    pub current: Option<Current>,
    /// Branches still to be aligned, in order.
    pub queue: Vec<String>,
    pub rewritten: Vec<String>,
    pub updated: Vec<String>,
    #[serde(default)]
    pub sync: SyncData,
}

/// On-disk location of gsmr data: `<git-common-dir>/gsmr`.
pub struct Store {
    dir: PathBuf,
}

pub struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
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

    fn op_path(&self) -> PathBuf {
        self.dir.join("op.json")
    }

    /// Kind of operation (`restack`, `sync`) interrupted by a conflict, if any.
    pub fn operation(&self) -> Option<String> {
        let raw = fs::read_to_string(self.op_path()).ok()?;
        let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
        Some(v["operation"].as_str().unwrap_or("unknown").to_string())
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
        let body = serde_json::to_string_pretty(op).expect("op serializes");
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

    pub fn lock(&self) -> Result<Lock> {
        fs::create_dir_all(&self.dir).map_err(|e| io_err("cannot create gsmr dir", e))?;
        let path = self.dir.join("state.lock");
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    Error::State(format!(
                        "another gsmr process holds {} (remove it if it is stale)",
                        path.display()
                    ))
                } else {
                    io_err("cannot create lock", e)
                }
            })?;
        Ok(Lock(path))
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
