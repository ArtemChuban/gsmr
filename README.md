# gsmr

A CLI for managing stacked merge requests on GitLab: chains of MRs where each one targets the branch of the previous one instead of the default branch.

gsmr only does what `git` and `glab` cannot. It remembers which branch sits on top of which, and keeps the stack aligned. Create branches with `git`, merge requests with `glab`, and push with `git`.

## Requirements

- Rust 1.85 or newer (edition 2024) to build
- `git` 2.31 or newer
- [`glab`](https://gitlab.com/gitlab-org/cli) for `sync` and `ls --remote`

## Install

```bash
cargo install --git https://github.com/ArtemChuban/gsmr --tag v0.3.0 --locked
```

From a local checkout:

```bash
cargo install --path .
```

## Quick start

```bash
git switch -c feat-a && git commit ...
gsmr track feat-a --parent main

git switch -c feat-b && git commit ...
gsmr track feat-b --parent feat-a

gsmr ls          # look at the stack
```

After amending `feat-a`:

```bash
gsmr restack     # rebase the descendants onto the new feat-a
git push --force-with-lease --force-if-includes origin feat-a feat-b   # the exact line is printed
```

The same from anywhere, e.g. from a detached worktree: `gsmr restack feat-b`. The worktree has to be clean and is left where it was.

After `feat-a` has been merged:

```bash
gsmr sync        # fetch, re-parent, rebase onto fresh main, retarget MRs, delete merged branches
```

## Commands

| Command | What it does |
| --- | --- |
| `track <branch> [--parent P] [--base SHA]` | Start tracking a branch, or re-parent a tracked one. Without `--parent`, the parent is the target branch of the branch's open MR. |
| `untrack <branch>` | Stop tracking. The git branch is left alone. |
| `ls [--all] [--remote]` | Show the tree. `--remote` adds MR state, draft flag, pipeline status and target mismatches. |
| `parent [branch]` | Print the parent of a branch (default: the current one). |
| `base [branch]` | Print the commit after which the branch's own commits start. |
| `restack [branch \| --all] [--push] [--dry-run]` | Rebase branches onto their parents. Default scope: the current stack; with `branch`, its stack, without switching to it. `--push` pushes the changed branches. |
| `sync [--all] [--push] [--dry-run]` | Fetch, find merged branches, move the stack onto the fresh trunk, retarget MRs, delete merged branches. `--push` pushes the changed branches. |
| `continue` / `abort` | Resume or cancel an operation stopped by a conflict or interrupted. |
| `completions <shell>` | Print a shell completion script (bash, zsh, fish, elvish, powershell). |

Run `gsmr <command> --help` for details and examples.

## How it works

For every tracked branch gsmr stores its parent and a `base`: the commit of the parent the branch currently sits on. The branch's own commits are `base..branch`. When a parent is amended, rebased or squash-merged, the branch is moved with `git rebase --onto <new parent> <base> <branch>`.

Branch status in `ls`: `ok`, `needs-restack`, `missing`.

State lives in `<git-common-dir>/gsmr` (`state.json`, `op.json`), so it is shared by worktrees and never committed. Commands that change it hold an OS lock on the `lock` file there, which is released when the process ends. `op.json` is the journal of an unfinished operation: it is written before the first change, and what has happened since is read from git. The trunk and remote are detected once from `refs/remotes/origin/HEAD`.

gsmr pushes only on request (`restack --push`, `sync --push`). Otherwise, after `restack` or `sync` it prints the `git push` command. Both cover the rewritten branches and the branches of the stack that are already on the remote but have local changes, such as an amended parent. The push uses `--force-with-lease --force-if-includes`, so git rejects it if somebody else has pushed commits you do not have.

A branch that is checked out in another worktree is rebased in that worktree, which stays on it. The worktree must be clean (untracked files do not count) and have no unfinished rebase, merge, cherry-pick, revert or bisect; otherwise `restack` and `sync` change nothing and fail with `branch_in_other_worktree`. `sync` does not delete a merged branch that is checked out in another worktree.

`sync` treats a branch as merged only if all of its commits are in the merged MR or in the trunk. Otherwise the branch is kept and a warning is printed.

## Dry run

`restack --dry-run` and `sync --dry-run` show what the same command would do, without doing it:

```bash
gsmr sync --dry-run
gsmr restack feat-b --dry-run --json
```

The plan comes from the same code as the real run, and the command fails with the same errors. It lists the branches to be rebased (onto what, how many commits, in which worktree) or to get a new base only, and the branches to push; `sync` also lists the trunk changes, merged branches (deleted or kept, and why), new parents, MR retargets and warnings. `sync --dry-run` does run `git fetch` (without tags): only remote-tracking refs and objects change. Conflicts are not predicted.

With `--json` everything is inside `plan`, and `status` is `planned` or `up_to_date`:

```json
{"ok": true, "dry_run": true, "operation": "restack", "status": "planned", "plan": {
  "branches": [{"branch": "b", "action": "rebase", "onto": "a", "commits": 1, "worktree": "/path"}],
  "push": {"branches": ["b"], "will_push": false}}}
```

## Conflicts

`restack` and `sync` stop on a rebase conflict with exit code 2 and list the files. Resolve them, `git add` the files, then run `gsmr continue`, or run `gsmr abort`. While an operation is stopped, other commands that change branches or gsmr data are refused.

The output names the worktree where the conflicts are. `gsmr continue` and `gsmr abort` can be run from any worktree of the repository: they act where the operation was started and where the rebase stopped. If that worktree has been removed, `gsmr abort` clears the operation.

An operation interrupted by a signal or a crash is resumed the same way: `gsmr continue` finishes it, `gsmr abort` cancels it. If git is still running or left an `index.lock` behind, they fail and keep the operation, so they can be retried.

## Scripting

Every command accepts `--json` and prints exactly one object on stdout: `{"ok": true, ...}` or `{"ok": false, "error": {"code", "message", "hint"}}`. If a command fails after it has already changed something, `error` also has `rewritten` and `merged_not_deleted`.

`parent` and `base` print one line with just the value (with `--json`: `branch` plus `parent` or `base`), so they fit into other commands:

```bash
glab mr create --target-branch "$(gsmr parent)"
git rebase -i --autosquash "$(gsmr base)"   # only the commits of this branch
git log "$(gsmr base feat-b)..feat-b"
```

`base` is not just the stored one: it follows a branch that was moved by hand, so `base..branch` never has commits of the parent. Both commands only read and work while an operation is stopped.

Exit codes: `0` success, `1` error, `2` stopped and needs user action.

Error codes: `not_a_repo`, `dirty_worktree`, `operation_in_progress`, `no_operation`, `branch_not_found`, `not_tracked`, `parent_required`, `parent_not_tracked`, `cycle`, `has_children`, `is_trunk`, `trunk_unknown`, `invalid_base`, `base_lost`, `branch_in_other_worktree`, `glab_failed`, `state_error`, `git_failed`.

Environment: `GSMR_GIT` and `GSMR_GLAB` override the `git` and `glab` binaries.

## Shell completion

Completes commands, flags and branch names (with fuzzy matching).

```bash
gsmr completions bash > ~/.local/share/bash-completion/completions/gsmr
gsmr completions zsh  > ~/.zfunc/_gsmr
gsmr completions fish > ~/.config/fish/completions/gsmr.fish
```

The script calls `gsmr` on every <kbd>Tab</kbd>, so the binary must be in `$PATH`.

## Development

```bash
cargo build
cargo test
cargo clippy --all-targets
cargo fmt
```

Integration tests build real temporary git repos and use a fake `glab` script.

## License

MIT
