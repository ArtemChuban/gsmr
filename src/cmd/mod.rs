pub mod log;
pub mod track;
pub mod untrack;

use crate::error::{Error, Result};
use crate::git::Git;
use crate::state::{State, Store};

pub struct Ctx {
    pub git: Git,
    pub store: Store,
}

impl Ctx {
    pub fn open() -> Result<Ctx> {
        let git = Git::new();
        let dir = git.common_dir()?.ok_or(Error::NotARepo)?;
        Ok(Ctx {
            git,
            store: Store::new(dir),
        })
    }

    pub fn load(&self) -> Result<State> {
        self.store.load(&self.git)
    }

    /// Preconditions shared by all mutating commands.
    pub fn require_idle_and_clean(&self) -> Result<()> {
        if let Some(op) = self.store.operation() {
            return Err(Error::OperationInProgress(op));
        }
        if self.git.is_dirty()? {
            return Err(Error::DirtyWorktree);
        }
        Ok(())
    }
}

pub fn short(sha: &str) -> &str {
    &sha[..sha.len().min(8)]
}
