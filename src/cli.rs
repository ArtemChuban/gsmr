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
`{\"ok\": true, ...}` or `{\"ok\": false, \"error\": {\"code\", \"message\", \"hint\"}}`. Without it, `parent` and `base` \
print just the value.\n\
Exit codes: 0 success, 1 error, 2 stopped and needs user action (e.g. a rebase conflict).\n\n\
Error codes (`error.code`): not_a_repo, dirty_worktree, operation_in_progress, no_operation, \
branch_not_found, not_tracked, parent_required, parent_not_tracked, cycle, has_children, \
is_trunk, trunk_unknown, invalid_base, base_lost, branch_in_other_worktree, glab_failed, \
state_error, git_failed.",
    after_help = "\
Typical flow:
  git switch -c feat-a && git commit ... && gsmr track feat-a --parent main
  git switch -c feat-b && git commit ... && gsmr track feat-b --parent feat-a
  gsmr ls                  # look at the stack
  gsmr restack             # after amending feat-a
  gsmr sync                # after feat-a was merged"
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
  gsmr track feat-b                                  # parent = target branch of feat-b's open MR (needs glab)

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
Examples:
  gsmr ls                    # the tree of the current branch
  gsmr ls --all              # every tree
  gsmr ls --remote --json    # with MR state, pipeline and target-mismatch

By default shows the tree that contains the current branch (all trees if the
current branch is not tracked). Status is one of: ok, needs-restack, missing.

With --remote every branch that has a merge request is looked up with `glab`
(in parallel; branches without a cached MR are searched by source branch and the
number is cached). It adds the MR state, draft flag, `detailed_merge_status`,
head pipeline status and `target-mismatch` (the MR targets a branch other than
the tracked parent; `gsmr sync` fixes that). In JSON this is the `remote` object.")]
    Ls {
        /// Show all trees
        #[arg(short, long)]
        all: bool,
        /// Query GitLab for the state of each merge request
        #[arg(long)]
        remote: bool,
        /// Colorize the output (default: only on a terminal; honors NO_COLOR)
        #[arg(long, value_enum, default_value_t = ColorMode::Auto)]
        color: ColorMode,
    },
    /// Print the parent of a branch (default: the current one)
    #[command(after_help = "\
Examples:
  gsmr parent                                          # the parent of the current branch
  gsmr parent feat-b
  glab mr create --target-branch \"$(gsmr parent)\"

Prints exactly one line, the name of the parent. Only reads gsmr's data, so it also
works for a branch that is gone from git and while an operation is stopped.")]
    Parent {
        /// Tracked branch
        #[arg(add = complete::tracked_branch())]
        branch: Option<String>,
    },
    /// Print the commit after which a branch's own commits start
    #[command(after_help = "\
Examples:
  git rebase -i --autosquash \"$(gsmr base)\"    # only the branch's own commits
  git log \"$(gsmr base feat-b)..feat-b\"

Prints exactly one line, a full commit id, such that `<base>..<branch>` has no commits
of other branches. It is found from the stored base and the tip of the parent (for the
trunk: the local branch and `<remote>/<trunk>`), so it stays right after the branch
was moved by hand. Read-only: no fetch, and it works while an operation is stopped.")]
    Base {
        /// Tracked branch
        #[arg(add = complete::tracked_branch())]
        branch: Option<String>,
    },
    /// Rebase branches onto their parents (default: the stack of the current branch)
    #[command(after_help = "\
Examples:
  gsmr restack          # current branch's ancestors, itself and all descendants
  gsmr restack feat-b   # the stack of feat-b, without switching to it
  gsmr restack --all    # every tracked tree
  gsmr restack --push   # restack, then push the changed branches
  gsmr restack --dry-run

With a branch name the worktree stays where it was (on its branch, or detached at
the same commit), also after `gsmr continue` and `gsmr abort`. It has to be clean.

Branches whose parent still equals their base are left untouched. A branch checked
out in another worktree is rebased there; that worktree must be clean and have no
unfinished rebase, merge, cherry-pick, revert or bisect, otherwise nothing is
changed (error `branch_in_other_worktree`). On a conflict
gsmr stops with exit code 2 and prints the files and the next step; resolve them,
`git add` the files and run `gsmr continue` (or `gsmr abort`). Afterwards push with
the `push` command from the output, or pass --push to let gsmr run it (also after
`gsmr continue`). It covers the rewritten branches and those already on the remote
that have local changes, and is rejected if somebody else pushed to them.

--dry-run shows what the same command would do: which branches would be rebased (onto
what, how many commits, in which worktree) or only get a new base, and which would be
pushed. It changes nothing and fails with the same errors. Conflicts are not predicted.
With --json everything is inside `plan`; `status` is `planned` or `up_to_date`.")]
    Restack {
        /// Restack the stack of this branch instead of the current one
        #[arg(conflicts_with = "all", add = complete::tracked_branch())]
        branch: Option<String>,
        /// Restack every tracked tree, not only the current stack
        #[arg(short, long)]
        all: bool,
        /// Push the changed branches when done (never overwrites commits of others)
        #[arg(short, long)]
        push: bool,
        /// Only show what the command would do
        #[arg(long)]
        dry_run: bool,
    },
    /// Fetch, detect merged branches, move the stack onto the fresh trunk, retarget MRs
    #[command(after_help = "\
Examples:
  gsmr sync          # the stack of the current branch
  gsmr sync --all    # every tracked tree
  gsmr sync --push   # sync, then push the changed branches
  gsmr sync --dry-run

Steps: `git fetch`; find merged branches (merge request state `merged`, or, without
an MR, a branch whose commits are already in `<remote>/<trunk>`); re-parent their
children onto the merged branch's parent; rebase the stack onto `<remote>/<trunk>`;
retarget MRs whose target branch differs from the tracked parent (`glab mr update`);
delete merged local branches and untrack them (if one was checked out, switch to its
parent). A branch with commits that are not in its merged MR is kept, with a warning;
a merged branch checked out in another worktree is not deleted. Other worktrees and
conflicts are handled as for restack (exit code 2: `gsmr continue` / `gsmr abort`).
Nothing is pushed unless you pass --push; otherwise push the branches listed in `push`
yourself. Needs `glab`.

--dry-run shows what the same command would do and fails with the same errors. It does
run `git fetch` (without tags), since a plan based on old data would be wrong: only
remote-tracking refs and objects are updated. Local branches, worktrees, gsmr data and
GitLab stay as they are (`glab` is only asked). Conflicts are not predicted. With
--json everything is inside `plan`; `status` is `planned` or `up_to_date`.")]
    Sync {
        /// Sync every tracked tree, not only the current stack
        #[arg(short, long)]
        all: bool,
        /// Push the changed branches when done (never overwrites commits of others)
        #[arg(short, long)]
        push: bool,
        /// Only show what the command would do
        #[arg(long)]
        dry_run: bool,
    },
    /// Continue an operation stopped by a conflict or interrupted
    #[command(after_help = "\
Resolve the conflicts in the worktree named in the output and `git add` the files
first. Also finishes an operation that was interrupted (e.g. the process was
killed). Works from any worktree of the repository.")]
    Continue,
    /// Cancel an operation stopped by a conflict or interrupted
    #[command(after_help = "\
Aborts the rebase in progress and returns to the original branch. Branches that
were already aligned stay aligned. Works from any worktree of the repository.")]
    Abort,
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

#[derive(clap::ValueEnum, Clone, Copy, PartialEq, Debug)]
pub enum ColorMode {
    Auto,
    Always,
    Never,
}
