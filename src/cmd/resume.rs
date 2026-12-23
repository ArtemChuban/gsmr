use std::path::{Path, PathBuf};

use serde_json::json;

use super::Ctx;
use super::restack::{complete, conflict_out, drive, preflight, restore_original};
use super::sync::apply_to_state;
use crate::error::{Error, Result};
use crate::git::Git;
use crate::output::Out;
use crate::state::{Current, Op, State};

pub fn run_continue(ctx: &Ctx) -> Result<Out> {
    let _lock = ctx.store.lock()?;
    let mut op = ctx.store.load_op()?.ok_or(Error::NoOperation)?;
    let mut st = ctx.load()?;
    let origin = locate(ctx, &mut op)?;
    let current = op.current.as_ref().and_then(|c| c.worktree.as_ref());
    for path in current.into_iter().chain([&origin]) {
        if !exists(path) {
            return Err(Error::GitFailed(format!(
                "the worktree {} of this {} no longer exists; run `gsmr abort`",
                path.display(),
                op.operation
            )));
        }
    }
    let ctx = &ctx.in_worktree(&origin);
    let git = &ctx.git;
    let interrupted = op.running;
    op.running = true;

    // where the operation stands is read from git, not from `op.json`
    if let Some(cur) = op.current.clone() {
        let path = cur.worktree.as_ref().expect("located");
        let there = git.at(path);
        let done =
            |git: &Git| git.is_ancestor(&cur.onto_sha, &format!("refs/heads/{}", cur.branch));
        if let Some(head) = there.rebasing()? {
            if let Some(other) = head.filter(|b| *b != cur.branch) {
                return Err(Error::GitFailed(format!(
                    "{} is rebasing `{other}`, not `{}`: finish or abort that rebase first",
                    path.display(),
                    cur.branch
                )));
            }
            ensure_worktrees(ctx, &st, &op, Some(&cur.branch))?;
            ctx.store.save_op(&op)?;
            let out = there.output(&["rebase", "--continue"])?;
            if !out.status.success() {
                if there.rebase_in_progress()? {
                    // unresolved files, or the next commit conflicts
                    return conflict_out(ctx, &mut op);
                }
                return Err(Error::GitFailed(format!(
                    "git rebase --continue failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )));
            }
            if !done(git)? {
                return Err(not_rebased(&cur));
            }
            complete(ctx, &mut st, &mut op)?;
        } else if done(git)? {
            complete(ctx, &mut st, &mut op)?;
        } else if git.rev_parse(&format!("refs/heads/{}", cur.branch))? == Some(cur.old_tip.clone())
        {
            // the rebase has not started
            op.queue.insert(0, cur.branch);
            op.current = None;
        } else {
            return Err(not_rebased(&cur));
        }
    }
    ensure_worktrees(ctx, &st, &op, None)?;
    drive(ctx, &mut st, &mut op, interrupted)
}

/// Fails while nothing has changed yet if a worktree the queue needs cannot be
/// rebased in. Other problems are left to the operation itself.
fn ensure_worktrees(ctx: &Ctx, st: &State, op: &Op, moved: Option<&str>) -> Result<()> {
    let mut st = st.clone();
    apply_to_state(&mut st, &op.sync);
    match preflight(ctx, &st, &op.queue, op.operation == "sync", moved) {
        Err(e @ Error::BranchInOtherWorktree { .. }) => Err(e),
        _ => Ok(()),
    }
}

fn not_rebased(cur: &Current) -> Error {
    Error::GitFailed(format!(
        "no rebase is in progress and `{}` is not rebased onto `{}`; run `gsmr abort`",
        cur.branch, cur.onto
    ))
}

/// Returns the worktree the operation was started in and makes sure that `op` knows
/// where its rebase runs. `op.json` of 0.2.4 has neither: the rebase is then looked
/// for in every worktree, and the operation started where it is.
fn locate(ctx: &Ctx, op: &mut Op) -> Result<PathBuf> {
    if let Some(cur) = op.current.as_mut().filter(|c| c.worktree.is_none()) {
        for worktree in ctx.git.worktrees()? {
            let path = worktree.path;
            if exists(&path) && ctx.git.at(&path).rebasing()? == Some(Some(cur.branch.clone())) {
                cur.worktree = Some(path);
                break;
            }
        }
        if cur.worktree.is_none() {
            return Err(Error::GitFailed(format!(
                "no worktree has a rebase of `{}` in progress, and {} does not say where the \
                 {} ran; nothing was changed (delete that file to drop the operation)",
                cur.branch,
                ctx.store.op_path().display(),
                op.operation
            )));
        }
    }
    if op.worktree.is_none() {
        op.worktree = Some(match op.current.as_ref().and_then(|c| c.worktree.clone()) {
            Some(path) => path,
            None => ctx.git.toplevel()?,
        });
    }
    Ok(op.worktree.clone().expect("just set"))
}

fn exists(worktree: &Path) -> bool {
    worktree.join(".git").exists()
}

pub fn run_abort(ctx: &Ctx) -> Result<Out> {
    let _lock = ctx.store.lock()?;
    let mut op = ctx.store.load_op()?.ok_or(Error::NoOperation)?;
    let origin = locate(ctx, &mut op)?;
    let mut missing: Vec<PathBuf> = Vec::new();
    let current = op.current.as_ref().and_then(|c| c.worktree.clone());

    // a git process left by a killed run would go on after the operation is gone
    for path in current.iter().chain([&origin]).filter(|p| exists(p)) {
        let lock = ctx.git.at(path).git_path("index.lock")?;
        if lock.exists() {
            return Err(Error::GitFailed(format!(
                "{} exists: git is still running in {} or has crashed; nothing was changed, \
                 retry `gsmr abort` when it is gone",
                lock.display(),
                path.display()
            )));
        }
    }

    // `op.json` is removed only once the rebase is certainly gone
    if let Some(cur) = &op.current {
        let path = cur.worktree.as_ref().expect("located");
        if exists(path) {
            let there = ctx.git.at(path);
            // a rebase of another branch is not ours to cancel
            if there
                .rebasing()?
                .is_some_and(|b| b.is_none_or(|b| b == cur.branch))
            {
                there.run(&["rebase", "--abort"])?;
            }
        } else {
            missing.push(path.clone());
        }
    }
    // what was done before the interruption stays, so the state has to say so
    let done = match &op.current {
        Some(cur) => ctx
            .git
            .is_ancestor(&cur.onto_sha, &format!("refs/heads/{}", cur.branch))?,
        None => false,
    };
    if done || op.operation == "sync" {
        let mut st = ctx.load()?;
        apply_to_state(&mut st, &op.sync);
        if done {
            complete(ctx, &mut st, &mut op)?;
        } else {
            ctx.store.save(&st)?;
        }
    }
    if exists(&origin) {
        restore_original(&ctx.git.at(&origin), &op);
    } else if !missing.contains(&origin) {
        missing.push(origin);
    }
    ctx.store.clear_op()?;

    let branch = op.current.as_ref().map(|c| c.branch.clone());
    let mut text = match &branch {
        Some(b) => format!("aborted {}: rebase of `{b}` cancelled", op.operation),
        None => format!("aborted {}", op.operation),
    };
    for path in &missing {
        text.push_str(&format!(
            "\nworktree {} no longer exists: only the operation was cleared there \
             (see `git worktree prune`)",
            path.display()
        ));
    }
    let mut merged: Vec<&String> = Vec::new();
    for (name, _) in &op.sync.merged {
        if ctx.git.ref_exists(&format!("refs/heads/{name}"))? {
            merged.push(name);
        }
    }
    if !merged.is_empty() {
        text.push_str(&format!(
            "\nmerged branches left in git (no longer tracked): {}",
            merged
                .iter()
                .map(|b| b.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok(Out::new(
        json!({
            "status": "aborted",
            "operation": op.operation,
            "branch": branch,
            "rewritten": op.rewritten,
            "updated": op.updated,
            "merged_not_deleted": merged,
            "missing_worktrees": missing,
        }),
        text,
    ))
}
