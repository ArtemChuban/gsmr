use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("not inside a git repository")]
    NotARepo,
    #[error("working tree has uncommitted changes")]
    DirtyWorktree,
    #[error("another operation is in progress: {0}")]
    OperationInProgress(String),
    #[error("branch `{0}` does not exist in git")]
    BranchNotFound(String),
    #[error("branch `{0}` is not tracked")]
    NotTracked(String),
    #[error("cannot determine the parent of `{0}`")]
    ParentRequired(String),
    #[error("parent `{0}` is not tracked")]
    ParentNotTracked(String),
    #[error(
        "`{parent}` is `{branch}` itself or lies above it in the tree, which would make a cycle"
    )]
    Cycle { branch: String, parent: String },
    #[error("branch `{branch}` has children: {}", .children.join(", "))]
    HasChildren {
        branch: String,
        children: Vec<String>,
    },
    #[error("`{0}` is the trunk branch and cannot be tracked")]
    IsTrunk(String),
    #[error("cannot determine the trunk branch")]
    TrunkUnknown,
    #[error("`{0}` is not a valid base commit for this branch")]
    InvalidBase(String),
    #[error("no operation is in progress")]
    NoOperation,
    #[error(
        "cannot restore the base of `{branch}`: no version of `{parent}` in its reflog is an ancestor of `{branch}`"
    )]
    BaseLost { branch: String, parent: String },
    #[error("branch `{0}` is checked out in another worktree")]
    BranchInOtherWorktree(String),
    #[error("{0}")]
    GlabFailed(String),
    #[error("{0}")]
    State(String),
    #[error("{0}")]
    GitFailed(String),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Error::NotARepo => "not_a_repo",
            Error::DirtyWorktree => "dirty_worktree",
            Error::OperationInProgress(_) => "operation_in_progress",
            Error::BranchNotFound(_) => "branch_not_found",
            Error::NotTracked(_) => "not_tracked",
            Error::ParentRequired(_) => "parent_required",
            Error::ParentNotTracked(_) => "parent_not_tracked",
            Error::Cycle { .. } => "cycle",
            Error::HasChildren { .. } => "has_children",
            Error::IsTrunk(_) => "is_trunk",
            Error::TrunkUnknown => "trunk_unknown",
            Error::InvalidBase(_) => "invalid_base",
            Error::NoOperation => "no_operation",
            Error::BaseLost { .. } => "base_lost",
            Error::BranchInOtherWorktree(_) => "branch_in_other_worktree",
            Error::GlabFailed(_) => "glab_failed",
            Error::State(_) => "state_error",
            Error::GitFailed(_) => "git_failed",
        }
    }

    pub fn hint(&self) -> Option<String> {
        Some(match self {
            Error::NotARepo => "run gsmr inside a git repository".into(),
            Error::DirtyWorktree => "commit or stash your changes first".into(),
            Error::OperationInProgress(_) => {
                "finish it with `gsmr continue` or cancel it with `gsmr abort`".into()
            }
            Error::BranchNotFound(b) => format!("create it first: `git switch -c {b}`"),
            Error::NotTracked(b) => format!("start tracking it: `gsmr track {b} --parent <parent>`"),
            Error::ParentRequired(b) => format!("there is no open merge request for it; pass the parent explicitly: `gsmr track {b} --parent <parent>`"),
            Error::ParentNotTracked(p) => format!(
                "track `{p}` first: `gsmr track {p} --parent <its parent>` (parent must be the trunk or a tracked branch)"
            ),
            Error::Cycle { .. } => "choose a parent that is not a descendant of the branch".into(),
            Error::HasChildren { children, .. } => format!(
                "move the children to another parent first: `gsmr track {} --parent <new parent>`",
                children[0]
            ),
            Error::IsTrunk(_) => "only non-trunk branches are tracked".into(),
            Error::TrunkUnknown => {
                "set `refs/remotes/origin/HEAD` (`git remote set-head origin -a`) or create a `main`/`master` branch".into()
            }
            Error::InvalidBase(_) => "base must be a commit that is an ancestor of the branch".into(),
            Error::NoOperation => "there is nothing to continue or abort".into(),
            Error::BaseLost { branch, .. } => format!(
                "find the commit of the parent the branch was built on and pass it: `gsmr track {branch} --base <sha>`"
            ),
            Error::BranchInOtherWorktree(_) => {
                "switch that worktree to another branch (or remove it), then retry".into()
            }
            Error::GlabFailed(_) => {
                "check that `glab` is installed and authenticated (`glab auth status`) and that the repository has a GitLab remote".into()
            }
            Error::State(_) | Error::GitFailed(_) => return None,
        })
    }
}

pub type Result<T> = std::result::Result<T, Error>;
