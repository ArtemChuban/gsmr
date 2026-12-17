use serde_json::json;

use super::Ctx;
use super::restack::{conflict_out, drive, restore_original, set_base};
use crate::error::{Error, Result};
use crate::output::Out;

pub fn run_continue(ctx: &Ctx) -> Result<Out> {
    let _lock = ctx.store.lock()?;
    let mut op = ctx.store.load_op()?.ok_or(Error::NoOperation)?;
    let mut st = ctx.load()?;
    let git = &ctx.git;

    if let Some(cur) = op.current.take() {
        if git.rebase_in_progress()? {
            let out = git.output(&["rebase", "--continue"])?;
            if !out.status.success() {
                if git.rebase_in_progress()? {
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

pub fn run_abort(ctx: &Ctx) -> Result<Out> {
    let _lock = ctx.store.lock()?;
    let op = ctx.store.load_op()?.ok_or(Error::NoOperation)?;
    let git = &ctx.git;
    if git.rebase_in_progress()? {
        git.run(&["rebase", "--abort"])?;
    }
    restore_original(git, &op);
    ctx.store.clear_op()?;
    let branch = op.current.as_ref().map(|c| c.branch.clone());
    let text = match &branch {
        Some(b) => format!("aborted {}: rebase of `{b}` cancelled", op.operation),
        None => format!("aborted {}", op.operation),
    };
    let merged: Vec<&String> = op.sync.merged.iter().map(|(b, _)| b).collect();
    let mut text = text;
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
        }),
        text,
    ))
}
