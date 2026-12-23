use std::path::{Path, PathBuf};

use serde_json::json;

use super::Ctx;
use super::restack::{conflict_out, drive, restore_original, set_base};
use crate::error::{Error, Result};
use crate::output::Out;
use crate::state::Op;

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

    if let Some(cur) = op.current.take() {
        let there = git.at(cur.worktree.as_ref().expect("located"));
        if there.rebase_in_progress()? {
            let out = there.output(&["rebase", "--continue"])?;
            if !out.status.success() {
                if there.rebase_in_progress()? {
                    // unresolved files, or the next commit conflicts
                    op.current = Some(cur);
                    return conflict_out(ctx, &op);
                }
                return Err(Error::GitFailed(format!(
                    "git rebase --continue failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )));
            }
        } else if !git.is_ancestor(&cur.onto_sha, &format!("refs/heads/{}", cur.branch))? {
            op.current = Some(cur.clone());
            return Err(Error::GitFailed(format!(
                "no rebase is in progress and `{}` is not rebased onto `{}`; run `gsmr abort`",
                cur.branch, cur.onto
            )));
        }
        set_base(&mut st, &cur.branch, &cur.onto_sha);
        let new_tip = git.rev_parse(&format!("refs/heads/{}", cur.branch))?;
        if new_tip.as_deref() == Some(&cur.old_tip) {
            op.updated.push(cur.branch);
        } else {
            op.rewritten.push(cur.branch);
        }
        ctx.store.save(&st)?;
    }
    drive(ctx, &mut st, &mut op)
}

/// Returns the worktree the operation was started in and makes sure that `op` knows
/// where its rebase runs. `op.json` of 0.2.4 has neither: the rebase is then looked
/// for in every worktree, and the operation started where it is.
fn locate(ctx: &Ctx, op: &mut Op) -> Result<PathBuf> {
    if let Some(cur) = op.current.as_mut().filter(|c| c.worktree.is_none()) {
        for path in ctx.git.worktrees()? {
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
    let merged: Vec<&String> = op.sync.merged.iter().map(|(b, _)| b).collect();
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
