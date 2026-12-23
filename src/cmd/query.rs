//! `parent` and `base`: read-only answers for scripts. No lock, nothing is written,
//! and they work while an operation is stopped.

use serde_json::json;

use super::Ctx;
use super::restack::{recover_base, remote_trunk_ref};
use crate::error::{Error, Result};
use crate::output::Out;
use crate::state::{Branch, State};

pub fn run_parent(ctx: &Ctx, branch: Option<String>) -> Result<Out> {
    let st = ctx.load()?;
    let (name, br) = tracked(ctx, &st, branch, "parent")?;
    Ok(Out::new(
        json!({ "branch": name, "parent": br.parent }),
        br.parent.clone(),
    ))
}

pub fn run_base(ctx: &Ctx, branch: Option<String>) -> Result<Out> {
    let st = ctx.load()?;
    let (name, br) = tracked(ctx, &st, branch, "base")?;
    let base = own_commits_base(ctx, &st, &name, br)?;
    Ok(Out::new(
        json!({ "branch": name, "base": base }),
        base.clone(),
    ))
}

/// The tracked branch asked about: `branch`, else the current one.
fn tracked<'a>(
    ctx: &Ctx,
    st: &'a State,
    branch: Option<String>,
    command: &str,
) -> Result<(String, &'a Branch)> {
    let name = match branch {
        Some(name) => name,
        None => ctx.git.current_branch()?.ok_or_else(|| {
            Error::GitFailed(format!(
                "HEAD is detached: pass the branch name, `gsmr {command} <branch>`"
            ))
        })?,
    };
    if name == st.trunk {
        return Err(Error::IsTrunk(name));
    }
    match st.branches.get(&name) {
        Some(br) => Ok((name, br)),
        None => Err(Error::NotTracked(name)),
    }
}

/// The commit after which the branch's own commits start. The stored `base` alone is
/// outdated once the branch has been moved by hand.
fn own_commits_base(ctx: &Ctx, st: &State, name: &str, br: &Branch) -> Result<String> {
    let git = &ctx.git;
    let tip = git
        .rev_parse(&format!("refs/heads/{name}"))?
        .ok_or_else(|| Error::BranchNotFound(name.to_string()))?;

    let mut parent_refs = vec![format!("refs/heads/{}", br.parent)];
    if br.parent == st.trunk {
        // the local trunk branch often lags behind
        parent_refs.push(remote_trunk_ref(st));
    }
    let mut parents = Vec::new();
    for r in &parent_refs {
        parents.extend(git.rev_parse(r)?);
    }

    let mut candidates = Vec::new();
    for sha in std::iter::once(&br.base).chain(&parents) {
        if git.is_ancestor(sha, &tip)? {
            candidates.push(sha.clone());
        }
    }
    if !candidates.is_empty() {
        // The parent has moved on since the branch was put onto it by hand: what the
        // two share is not the branch's own either.
        for parent in &parents {
            candidates.extend(git.merge_base(parent, &tip)?.filter(|sha| *sha != tip));
        }
    }

    let mut best: Option<(usize, String)> = None;
    for sha in candidates {
        let n = git.count_commits(&sha, &tip)?;
        if best.as_ref().is_none_or(|(least, _)| n < *least) {
            best = Some((n, sha));
        }
    }
    if let Some((_, sha)) = best {
        return Ok(sha);
    }
    for r in &parent_refs {
        if let Some(sha) = recover_base(git, r, &tip)? {
            return Ok(sha);
        }
    }
    Err(Error::BaseLost {
        branch: name.to_string(),
        parent: br.parent.clone(),
    })
}
