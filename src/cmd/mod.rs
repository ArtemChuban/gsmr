pub mod dry_run;
pub mod ls;
pub mod query;
pub mod restack;
pub mod resume;
pub mod sync;
pub mod track;
pub mod untrack;

use std::path::Path;

use crate::error::{Error, Result};
use crate::git::Git;
use crate::glab::Glab;
use crate::state::{State, Store};

pub struct Ctx {
    pub git: Git,
    pub glab: Glab,
    pub store: Store,
}

impl Ctx {
    pub fn open() -> Result<Ctx> {
        let git = Git::new();
        let dir = git.common_dir()?.ok_or(Error::NotARepo)?;
        Ok(Ctx {
            git,
            glab: Glab::new(),
            store: Store::new(dir),
        })
    }

    /// The same context with git commands run in `worktree`.
    pub fn in_worktree(&self, worktree: &Path) -> Ctx {
        Ctx {
            git: self.git.at(worktree),
            glab: Glab::new(),
            store: self.store.clone(),
        }
    }

    pub fn load(&self) -> Result<State> {
        self.store.load(&self.git)
    }

    /// Precondition of commands that only touch gsmr state. Call with the lock held.
    pub fn require_idle(&self) -> Result<()> {
        if let Some(op) = self.store.operation() {
            return Err(Error::OperationInProgress(op));
        }
        Ok(())
    }

    /// Preconditions of commands that rewrite branches. Call with the lock held.
    pub fn require_idle_and_clean(&self) -> Result<()> {
        self.require_idle()?;
        if self.git.is_dirty()? {
            return Err(Error::DirtyWorktree);
        }
        Ok(())
    }
}

pub fn short(sha: &str) -> &str {
    &sha[..sha.len().min(8)]
}

#[cfg(test)]
mod tests {
    use super::short;

    #[test]
    fn short_truncates_to_eight() {
        assert_eq!(short("0123456789abcdef"), "01234567");
        assert_eq!(short("abc"), "abc");
        assert_eq!(short(""), "");
        assert_eq!(short("12345678"), "12345678");
    }
}
