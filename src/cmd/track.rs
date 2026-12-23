use serde_json::json;

use super::{Ctx, short};
use crate::error::{Error, Result};
use crate::graph;
use crate::output::Out;
use crate::state::Branch;

pub fn run(ctx: &Ctx, branch: String, parent: Option<String>, base: Option<String>) -> Result<Out> {
    let _lock = ctx.store.lock()?;
    ctx.require_idle()?;
    let mut st = ctx.load()?;
    let git = &ctx.git;

    if branch == st.trunk {
        return Err(Error::IsTrunk(branch));
    }
    if !git.ref_exists(&format!("refs/heads/{branch}"))? {
        return Err(Error::BranchNotFound(branch));
    }

    let existing = st.branches.get(&branch).cloned();
    let mut found_mr = None;
    let parent = match (&parent, &existing) {
        (Some(p), _) => p.clone(),
        (None, Some(e)) => e.parent.clone(),
        (None, None) => {
            // no parent given: the target branch of the branch's merge request
            let mr = ctx
                .glab
                .mr_for_branch(&branch)?
                .ok_or_else(|| Error::ParentRequired(branch.clone()))?;
            let target = mr.target_branch.clone();
            if target.is_empty() {
                return Err(Error::ParentRequired(branch));
            }
            found_mr = Some(mr.iid);
            target
        }
    };

    if parent != st.trunk && !st.branches.contains_key(&parent) {
        return Err(Error::ParentNotTracked(parent));
    }
    if parent == branch || graph::is_descendant(&st, &branch, &parent) {
        return Err(Error::Cycle { branch, parent });
    }
    let parent_ref = st
        .branch_ref(git, &parent)?
        .ok_or_else(|| Error::BranchNotFound(parent.clone()))?;
    let parent_tip = git
        .rev_parse(&parent_ref)?
        .ok_or_else(|| Error::BranchNotFound(parent.clone()))?;
    let branch_ref = format!("refs/heads/{branch}");

    let new_base = if let Some(b) = base {
        let sha = git
            .rev_parse(&b)?
            .ok_or_else(|| Error::InvalidBase(b.clone()))?;
        if !git.is_ancestor(&sha, &branch_ref)? {
            return Err(Error::InvalidBase(b));
        }
        sha
    } else if let Some(e) = &existing {
        e.base.clone()
    } else {
        match git.fork_point(&parent_ref, &branch_ref)? {
            Some(sha) => sha,
            None => git.merge_base(&parent_ref, &branch_ref)?.ok_or_else(|| {
                Error::GitFailed(format!("`{branch}` and `{parent}` have no common ancestor"))
            })?,
        }
    };

    let status = match &existing {
        None => "tracked",
        Some(e) if e.parent != parent || e.base != new_base => "updated",
        Some(_) => "unchanged",
    };
    let mr = found_mr.or(existing.as_ref().and_then(|e| e.mr));
    st.branches.insert(
        branch.clone(),
        Branch {
            parent: parent.clone(),
            base: new_base.clone(),
            mr,
        },
    );
    ctx.store.save(&st)?;

    let needs_restack = parent_tip != new_base;
    let mut text = format!(
        "{status} `{branch}` on top of `{parent}` (base {})",
        short(&new_base)
    );
    if needs_restack {
        text.push_str("\nit needs a restack: run `gsmr restack`");
    }
    Ok(Out::new(
        json!({
            "status": status,
            "branch": branch,
            "parent": parent,
            "base": new_base,
            "needs_restack": needs_restack,
            "mr": mr,
        }),
        text,
    ))
}
