use clap::{Parser, Subcommand};
use clap_complete::Shell;

use crate::complete;

#[derive(Parser)]
#[command(
    name = "gsmr",
    version,
    about = "Manage stacks of GitLab merge requests (chains and trees of branches)",
    long_about = "Manage stacks of GitLab merge requests.\n\n\
gsmr stores which branch sits on top of which (locally, in <git-common-dir>/gsmr) \
and does what follows from that. Create branches with `git`, MRs with `glab`, push with `git`.\n\n\
Every command accepts --json and then prints exactly one JSON object on stdout: \
`{\"ok\": true, ...}` or `{\"ok\": false, \"error\": {\"code\", \"message\", \"hint\"}}`.\n\
Exit codes: 0 success, 1 error, 2 stopped and needs user action."
)]
pub struct Cli {
    /// Print a single JSON object instead of human-readable text
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Start tracking a branch, or change the parent of a tracked one
    #[command(after_help = "\
Examples:
  gsmr track feat-a --parent main
  gsmr track feat-b --parent feat-a
  gsmr track feat-b --parent feat-a --base 1a2b3c4   # set the base explicitly
  gsmr track feat-b --parent main                    # re-parent an already tracked branch

The parent must be the trunk or an already tracked branch. Re-parenting keeps the
branch's base, so the branch becomes `needs-restack`.")]
    Track {
        /// Branch to track
        #[arg(add = complete::git_branch())]
        branch: String,
        /// Parent branch (the trunk or a tracked branch)
        #[arg(long, add = complete::parent_branch())]
        parent: Option<String>,
        /// Commit of the parent the branch currently sits on (default: fork point)
        #[arg(long)]
        base: Option<String>,
    },
    /// Stop tracking a branch (the git branch itself is left alone)
    #[command(after_help = "Refuses if the branch has children (error `has_children`).")]
    Untrack {
        /// Branch to untrack
        #[arg(add = complete::tracked_branch())]
        branch: String,
    },
    /// Show the tree of tracked branches
    #[command(after_help = "\
By default shows the tree that contains the current branch (all trees if the
current branch is not tracked). Status is one of: ok, needs-restack, missing.")]
    Log {
        /// Show all trees
        #[arg(long)]
        all: bool,
    },
    /// Print a shell completion script (completes commands, flags and branch names)
    #[command(after_help = "\
Examples:
  gsmr completions bash > ~/.local/share/bash-completion/completions/gsmr
  gsmr completions zsh  > ~/.zfunc/_gsmr          # ~/.zfunc must be in $fpath
  gsmr completions fish > ~/.config/fish/completions/gsmr.fish
  source <(gsmr completions bash)                 # current session only

The script calls `gsmr` on every <TAB>, so the binary must be in $PATH.")]
    Completions {
        /// Target shell
        shell: Shell,
    },
}
