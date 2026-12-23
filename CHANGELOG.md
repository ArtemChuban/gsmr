# Changelog

## Unreleased

### Added

- `gsmr parent [branch]` and `gsmr base [branch]` print the parent of a branch and the commit after which its own commits start, for use in other commands.
- `gsmr restack <branch>` restacks the stack of a branch without switching to it. The worktree stays on its branch or detached commit, also after `continue` and `abort`.
- `restack --dry-run` and `sync --dry-run` show what the command would do, computed by the same code as the real run.

### Changed

- `restack` and `sync` rebase a branch that is checked out in another worktree right there, if that worktree is clean. They are listed in the output (`rebased_in_worktrees` in `--json`). The `branch_in_other_worktree` error now means that such a worktree has uncommitted changes, has an unfinished operation or is gone.
- `sync` keeps a merged branch that is checked out in another worktree and names the worktree in `not_deleted`.

### Fixed

- `continue` and `abort` work from any worktree of the repository: `op.json` remembers where the operation was started and where its rebase stopped. Previously `abort` run elsewhere reported success while the rebase stayed unfinished and could no longer be continued.
- `abort` removes the operation only after the rebase is cancelled or found to be gone. If the worktree was removed, `abort` clears the operation and says so (`missing_worktrees` in `--json` output).
- The conflict output and the `operation_in_progress` error name the worktree (`worktree` in `--json` output).
- An operation interrupted by a signal or a crash can be finished with `continue` or cancelled with `abort`: `op.json` is written before anything changes, and `continue` reads from git how far the rebase got. An interrupted `sync` no longer forgets which branches were merged.
- A killed gsmr no longer leaves a lock behind. The lock is now an OS lock on `<git-common-dir>/gsmr/lock`; a `state.lock` left by an older version is ignored.
- The checks for an unfinished operation and uncommitted changes are made under the lock, so another process cannot slip in between.
- `continue` starts the rebase again if the branch is where it was before it (e.g. after `git rebase --abort` by hand). Previously it was refused.
- `sync` moves the local trunk branch only after every merge request lookup has succeeded.

## 0.2.4

### Fixed

- `sync` no longer deletes a branch with work that is not in its merged MR: commits added after the merge, or a new branch that reuses the name of an old merged one. Such a branch is kept, with a warning. Branches rebased by GitLab before the merge are still recognized as merged.
- `sync --push` no longer overwrites commits somebody else has pushed to a branch of the stack. All pushes, and the printed command, now use `--force-if-includes` along with `--force-with-lease`.
- `restack` and `sync` now also push (or list in the `push` command) branches that are already on the remote and have local changes, such as an amended parent. Previously only the rebased descendants were pushed. Branches left unpushed by an earlier run are listed again.
- `restack` and `sync` check for missing branches, branches checked out in other worktrees and lost bases before rewriting anything. If an operation still fails midway, the error reports what was already done (`rewritten` and `merged_not_deleted` in `--json` output).

## 0.2.3

### Fixed

- `ls --remote` no longer fails when another gsmr process holds the state lock: it prints the stack and skips caching the MR numbers.

## 0.2.2

### Changed

- `ls --remote` fetches the merge requests of the whole stack with one GraphQL request instead of running `glab` for every branch. It falls back to per-branch lookups when the project cannot be determined from `origin` or the request fails.

## 0.2.1

### Fixed

- `sync` now detects a merged MR for a tracked branch that has no local git branch: it is untracked and its children are re-parented. `ls --remote` shows the MR status of such branches too.

## 0.2.0

### Added

- `restack --push` and `sync --push`: push the rewritten branches with `git push --force-with-lease` once the operation is done, including after `gsmr continue`. The branches are listed in `pushed` in `--json` output.

## 0.1.1

### Fixed

- `sync` now follows a default branch that was renamed on the remote. When `<remote>/HEAD` points to another fetched branch, it becomes the trunk, and branches that sat on the old trunk are re-parented onto it. Previously the stored trunk went stale and `sync` rebased onto an outdated `<remote>/<old trunk>`. The change is reported as `trunk_changed` in `--json` output.

## 0.1.0

First release.

### Commands

- `track`: start tracking a branch under a parent (the trunk or another tracked branch), or re-parent a tracked one. Without `--parent`, the parent is taken from the target branch of the branch's open merge request. `--base` sets the commit the branch sits on explicitly.
- `untrack`: stop tracking a branch; the git branch is left alone.
- `ls`: show the tree of tracked branches with their status (`ok`, `needs-restack`, `missing`). `--all` shows every tree, `--remote` adds merge request state, draft flag, pipeline status and target mismatches from GitLab.
- `restack`: rebase branches onto their parents with `git rebase --onto`, moving only each branch's own commits. It works on the current stack by default; `--all` covers every tree.
- `sync`: fetch and find merged branches, either by merge request state or because their commits are already in the trunk. Their children are re-parented, the stack is rebased onto the fresh trunk, merge requests are retargeted, and merged local branches are deleted. Squash merges are handled.
- `continue` / `abort`: resume or cancel an operation stopped by a conflict.
- `completions`: shell completion scripts for bash, zsh, fish, elvish and PowerShell. Branch names are matched fuzzily.

### Behavior

- State is stored in `<git-common-dir>/gsmr` and is shared by worktrees.
- gsmr never creates branches or merge requests and never pushes. After `restack` and `sync` it prints the `git push --force-with-lease` command for the rewritten branches.
- Every command accepts `--json` and prints one JSON object. Error codes are stable.
- Exit codes: `0` success, `1` error, `2` stopped on a conflict and needs user action.
- Only `sync` and `ls --remote` need `glab`. The other commands need just `git`.
