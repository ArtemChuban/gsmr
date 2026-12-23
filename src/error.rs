use std::path::PathBuf;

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
    /// The worktree that has the branch checked out cannot be rebased in.
    #[error("branch `{branch}` is checked out in another worktree {}: {reason}", .path.display())]
    BranchInOtherWorktree {
        branch: String,
        path: PathBuf,
        reason: String,
        /// The directory of the worktree is gone.
        missing: bool,
    },
    #[error("{0}")]
    GlabFailed(String),
    #[error("{0}")]
    State(String),
    #[error("{0}")]
    GitFailed(String),
    /// `source` stopped an operation that had already changed something.
    #[error("{source}")]
    Partial {
        source: Box<Error>,
        /// Branches rewritten before the failure.
        rewritten: Vec<String>,
        /// Merged branches that are no longer tracked but still exist in git.
        merged_not_deleted: Vec<String>,
    },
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
            Error::BranchInOtherWorktree { .. } => "branch_in_other_worktree",
            Error::GlabFailed(_) => "glab_failed",
            Error::State(_) => "state_error",
            Error::GitFailed(_) => "git_failed",
            Error::Partial { source, .. } => source.code(),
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
            Error::BranchInOtherWorktree { missing: true, .. } => {
                "run `git worktree prune`, then retry".into()
            }
            Error::BranchInOtherWorktree { .. } => {
                "commit or stash the changes there, or finish what is in progress (or switch that worktree to another branch), then retry".into()
            }
            Error::GlabFailed(_) => {
                "check that `glab` is installed and authenticated (`glab auth status`) and that the repository has a GitLab remote".into()
            }
            Error::State(_) | Error::GitFailed(_) => return None,
            Error::Partial { source, .. } => return source.hint(),
        })
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn all() -> Vec<Error> {
        let s = || "x".to_string();
        vec![
            Error::NotARepo,
            Error::DirtyWorktree,
            Error::OperationInProgress(s()),
            Error::BranchNotFound(s()),
            Error::NotTracked(s()),
            Error::ParentRequired(s()),
            Error::ParentNotTracked(s()),
            Error::Cycle {
                branch: s(),
                parent: s(),
            },
            Error::HasChildren {
                branch: s(),
                children: vec![s()],
            },
            Error::IsTrunk(s()),
            Error::TrunkUnknown,
            Error::InvalidBase(s()),
            Error::NoOperation,
            Error::BaseLost {
                branch: s(),
                parent: s(),
            },
            Error::BranchInOtherWorktree {
                branch: s(),
                path: "/x".into(),
                reason: s(),
                missing: false,
            },
            Error::GlabFailed(s()),
            Error::State(s()),
            Error::GitFailed(s()),
        ]
    }

    #[test]
    fn help_lists_every_code() {
        use clap::CommandFactory;
        let help = crate::cli::Cli::command()
            .get_long_about()
            .expect("long_about")
            .to_string();
        let listed = help
            .split_once("Error codes (`error.code`): ")
            .expect("error code list in --help")
            .1;
        let listed: HashSet<_> = listed.trim_end_matches('.').split(", ").collect();
        let codes: HashSet<_> = all().iter().map(|e| e.code()).collect();
        assert_eq!(listed, codes, "--help error code list is out of sync");
    }

    #[test]
    fn codes_are_unique_snake_case_and_stable() {
        let codes: Vec<_> = all().iter().map(|e| e.code()).collect();
        let set: HashSet<_> = codes.iter().collect();
        assert_eq!(set.len(), codes.len(), "duplicate code in {codes:?}");
        for c in &codes {
            assert!(
                c.chars().all(|ch| ch.is_ascii_lowercase() || ch == '_'),
                "{c}"
            );
        }
        assert_eq!(Error::NotARepo.code(), "not_a_repo");
        assert_eq!(
            Error::HasChildren {
                branch: "a".into(),
                children: vec![]
            }
            .code(),
            "has_children"
        );
        let e = Error::BranchInOtherWorktree {
            branch: "a".into(),
            path: "/gone".into(),
            reason: "r".into(),
            missing: true,
        };
        assert_eq!(e.code(), "branch_in_other_worktree");
        assert!(e.hint().unwrap().contains("git worktree prune"));
    }

    #[test]
    fn every_error_has_a_message_and_only_state_and_git_lack_hints() {
        for e in all() {
            assert!(!e.to_string().is_empty());
            let expect_hint = !matches!(e, Error::State(_) | Error::GitFailed(_));
            assert_eq!(e.hint().is_some(), expect_hint, "{}", e.code());
        }
    }

    #[test]
    fn messages_mention_their_arguments() {
        assert!(
            Error::BranchNotFound("zed".into())
                .to_string()
                .contains("`zed`")
        );
        let e = Error::HasChildren {
            branch: "a".into(),
            children: vec!["b".into(), "c".into()],
        };
        assert_eq!(e.to_string(), "branch `a` has children: b, c");
        assert!(e.hint().unwrap().contains("gsmr track b --parent"));
        let e = Error::Cycle {
            branch: "a".into(),
            parent: "b".into(),
        };
        assert!(e.to_string().contains("`a`") && e.to_string().contains("`b`"));
        assert_eq!(Error::GlabFailed("boom".into()).to_string(), "boom");
        assert!(
            Error::OperationInProgress("sync".into())
                .to_string()
                .contains("sync")
        );
    }

    #[test]
    fn hints_name_the_fixing_command() {
        assert!(
            Error::NotTracked("f".into())
                .hint()
                .unwrap()
                .contains("gsmr track f --parent")
        );
        assert!(
            Error::BranchNotFound("f".into())
                .hint()
                .unwrap()
                .contains("git switch -c f")
        );
        assert!(
            Error::BaseLost {
                branch: "f".into(),
                parent: "p".into()
            }
            .hint()
            .unwrap()
            .contains("--base")
        );
        assert!(
            Error::ParentNotTracked("p".into())
                .hint()
                .unwrap()
                .contains("gsmr track p")
        );
        assert!(
            Error::OperationInProgress("x".into())
                .hint()
                .unwrap()
                .contains("gsmr continue")
        );
    }
}
