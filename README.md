# gsmr

A CLI for managing stacked merge requests on GitLab: chains of MRs where each one targets the branch of the previous one instead of the default branch.

gsmr only does what `git` and `glab` cannot. It remembers which branch sits on top of which, and keeps the stack aligned. Create branches with `git`, merge requests with `glab`, and push with `git`.

## Requirements

- Rust 1.85 or newer (edition 2024) to build
- `git`
- [`glab`](https://gitlab.com/gitlab-org/cli) for `sync` and `ls --remote`

## Install

```bash
cargo install --git https://github.com/ArtemChuban/gsmr --tag v0.2.2 --locked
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
git push --force-with-lease origin feat-a feat-b   # the exact line is printed
```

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
| `restack [--all] [--push]` | Rebase branches onto their parents. Default scope: the current stack. `--push` pushes the rewritten branches with `--force-with-lease`. |
| `sync [--all] [--push]` | Fetch, find merged branches, move the stack onto the fresh trunk, retarget MRs, delete merged branches. `--push` pushes the rewritten branches. |
| `continue` / `abort` | Resume or cancel an operation stopped by a conflict. |
| `completions <shell>` | Print a shell completion script (bash, zsh, fish, elvish, powershell). |

Run `gsmr <command> --help` for details and examples.

## How it works

For every tracked branch gsmr stores its parent and a `base`: the commit of the parent the branch currently sits on. The branch's own commits are `base..branch`. When a parent is amended, rebased or squash-merged, the branch is moved with `git rebase --onto <new parent> <base> <branch>`.

Branch status in `ls`: `ok`, `needs-restack`, `missing`.

State lives in `<git-common-dir>/gsmr` (`state.json`, `op.json`), so it is shared by worktrees and never committed. The trunk and remote are detected once from `refs/remotes/origin/HEAD`.

gsmr pushes only on request (`restack --push`, `sync --push`). Otherwise, after `restack` or `sync` it prints the `git push --force-with-lease` command for the rewritten branches.

## Conflicts

`restack` and `sync` stop on a rebase conflict with exit code 2 and list the files. Resolve them, `git add` the files, then run `gsmr continue`, or run `gsmr abort`. While an operation is stopped, other commands are refused.

## Scripting

Every command accepts `--json` and prints exactly one object on stdout: `{"ok": true, ...}` or `{"ok": false, "error": {"code", "message", "hint"}}`.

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
