use std::collections::HashSet;

use serde_json::json;

use super::restack::{
    Step, drive, elsewhere_json, elsewhere_lines, plan, push_branches, push_command,
    remote_trunk_ref, select_scope, unpushed_after,
};
use super::{Ctx, dry_run};
use crate::error::{Error, Result};
use crate::glab::Mr;
use crate::output::Out;
use crate::state::{Branch, Op, State, SyncData};

pub fn run(ctx: &Ctx, all: bool, push: bool, dry_run: bool) -> Result<Out> {
    let _lock = ctx.store.lock()?;
    ctx.require_idle_and_clean()?;
    let mut st = ctx.load()?;
    let git = &ctx.git;

    let prepared = prepare(ctx, &mut st, all, dry_run)?;
    if dry_run {
        return dry_run::sync(ctx, &mut st, &prepared, push);
    }
    let mut op = Op {
        operation: "sync".into(),
        original: prepared.original,
        original_sha: git.run(&["rev-parse", "HEAD"])?,
        worktree: Some(git.toplevel()?),
        current: None,
        queue: prepared.sync.scope.clone(),
        sync: prepared.sync,
        rewritten: vec![],
        updated: vec![],
        push,
        elsewhere: vec![],
        running: true,
    };
    drive(ctx, &mut st, &mut op, false)
}

/// What `sync` has decided to do.
pub struct Prepared {
    /// Branch of the current worktree (None: detached HEAD).
    pub original: Option<String>,
    /// The changes; `scope` lists the branches to align, parents before children.
    pub sync: SyncData,
    pub steps: Vec<(String, Step)>,
}

/// Fetches and decides what `sync` does. Apart from the fetch nothing changes:
/// `st` is updated in memory only, to the way it is going to be.
pub fn prepare(ctx: &Ctx, st: &mut State, all: bool, dry_run: bool) -> Result<Prepared> {
    let git = &ctx.git;
    let original = git.current_branch()?;
    let scope = select_scope(st, all, &original, "sync")?;

    // a dry run may only update remote-tracking refs, so it must not bring tags
    let mut fetch = vec!["fetch"];
    if dry_run {
        fetch.push("--no-tags");
    }
    fetch.push(&st.remote);
    git.run(&fetch)?;
    let trunk_changed = follow_remote_head(ctx, st)?;
    let trunk_ref = remote_trunk_ref(st);
    let trunk_tip = git
        .rev_parse(&trunk_ref)?
        .ok_or_else(|| Error::GitFailed(format!("`{trunk_ref}` does not exist after fetch")))?;

    // applied later, once `op.json` records it
    let trunk_updated = can_fast_forward(ctx, st, &trunk_tip)?;

    // find merged branches (nothing is modified until every lookup succeeded)
    let mut merged: Vec<String> = Vec::new();
    let mut mrs: Vec<(String, Option<u32>)> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for name in &scope {
        let tip = git.rev_parse(&format!("refs/heads/{name}"))?;
        let br = &st.branches[name];
        let mut mr = find_mr(ctx, br.mr, name)?;
        if let (Some(m), Some(tip)) = (&mr, &tip)
            && m.state == "merged"
            && !mr_contains(ctx, st, m, br, tip, &trunk_tip)?
        {
            // new work after the merge, or another branch that reuses the name
            warnings.push(format!(
                "MR !{} of `{name}` is merged, but the branch has commits that are not in it: \
                 the branch is kept",
                m.iid
            ));
            mr = None;
        }
        mrs.push((name.clone(), mr.as_ref().map(|m| m.iid)));
        let is_merged = match (&mr, &tip) {
            (Some(m), _) => m.state == "merged",
            // without an MR: its own commits are already in the trunk
            (None, Some(tip)) => *tip != br.base && git.is_ancestor(tip, &trunk_tip)?,
            // missing in git and no MR: the rebase step reports it
            (None, None) => false,
        };
        if is_merged {
            merged.push(name.clone());
        }
    }
    for (name, iid) in mrs {
        if let Some(b) = st.branches.get_mut(&name) {
            b.mr = iid;
        }
    }

    // re-parent the children of merged branches onto the nearest surviving ancestor
    let merged_set: HashSet<&String> = merged.iter().collect();
    let surviving_parent = |st: &State, start: &str| {
        let mut p = start.to_string();
        let mut guard = st.branches.len() + 1;
        while guard > 0
            && let Some(b) = st.branches.get(&p)
            && merged_set.contains(&p)
        {
            p = b.parent.clone();
            guard -= 1;
        }
        p
    };
    let reparented: Vec<(String, String)> = st
        .branches
        .iter()
        .filter(|(n, b)| !merged_set.contains(n) && merged_set.contains(&b.parent))
        .map(|(n, b)| (n.clone(), surviving_parent(st, &b.parent)))
        .collect();
    let merged_with_parent: Vec<(String, String)> = merged
        .iter()
        .map(|m| (m.clone(), surviving_parent(st, &st.branches[m].parent)))
        .collect();
    for (name, parent) in &reparented {
        if let Some(b) = st.branches.get_mut(name) {
            b.parent = parent.clone();
        }
    }
    for m in &merged {
        st.branches.remove(m);
    }
    let queue: Vec<String> = scope
        .into_iter()
        .filter(|n| st.branches.contains_key(n))
        .collect();
    let steps = plan(ctx, st, &queue, true, None)?;

    Ok(Prepared {
        original,
        sync: SyncData {
            trunk_updated,
            trunk_changed,
            trunk_tip: trunk_updated.then_some(trunk_tip),
            merged: merged_with_parent,
            reparented,
            warnings,
            scope: queue,
        },
        steps,
    })
}

/// Makes the changes `sync` decided on: the local trunk branch and `state.json`.
/// Safe to repeat: `continue` does so after an interruption.
pub fn apply(ctx: &Ctx, st: &mut State, sync: &mut SyncData) -> Result<()> {
    apply_to_state(st, sync);
    if let Some(tip) = &sync.trunk_tip {
        if !fast_forward_trunk(ctx, st, tip)? {
            let local = ctx.git.rev_parse(&format!("refs/heads/{}", st.trunk))?;
            sync.trunk_updated = local.as_ref() == Some(tip);
        }
        sync.trunk_tip = None;
    }
    ctx.store.save(st)
}

/// The part of `apply` that only concerns gsmr's own data.
pub fn apply_to_state(st: &mut State, sync: &SyncData) {
    if let Some((old, new)) = &sync.trunk_changed {
        rename_trunk(st, old, new);
    }
    for (name, parent) in &sync.reparented {
        if let Some(b) = st.branches.get_mut(name) {
            b.parent = parent.clone();
        }
    }
    for (name, _) in &sync.merged {
        st.branches.remove(name);
    }
}

fn rename_trunk(st: &mut State, old: &str, new: &str) {
    st.trunk = new.to_string();
    for b in st.branches.values_mut() {
        if b.parent == old {
            b.parent = new.to_string();
        }
    }
}

/// True if deleting the branch loses nothing: every commit of its own is in the merged
/// MR (as is, or rebased by GitLab) or in the trunk.
fn mr_contains(
    ctx: &Ctx,
    st: &State,
    mr: &Mr,
    br: &Branch,
    tip: &str,
    trunk_tip: &str,
) -> Result<bool> {
    let git = &ctx.git;
    if mr.sha.as_deref() == Some(tip) {
        return Ok(true);
    }
    if tip == br.base {
        // no commits of its own: merged only if the MR is known to belong to this branch
        return Ok(br.mr.is_some());
    }
    let outside_trunk = git.rev_list(&[tip, "--not", trunk_tip])?;
    if outside_trunk.is_empty() {
        return Ok(true);
    }
    let Some(sha) = &mr.sha else {
        return Ok(false);
    };
    if git.rev_parse(sha)?.is_none() {
        // the source branch is usually gone, but GitLab keeps this ref
        let mr_ref = format!("refs/merge-requests/{}/head", mr.iid);
        git.output(&["fetch", "-q", "--no-tags", &st.remote, &mr_ref])?;
        if git.rev_parse(sha)?.is_none() {
            return Ok(false);
        }
    }
    let outside_mr = git.rev_list(&[
        "--cherry-pick",
        "--right-only",
        &format!("{sha}...{tip}"),
        "--not",
        &br.base,
    ])?;
    Ok(!outside_mr.iter().any(|c| outside_trunk.contains(c)))
}

/// When `<remote>/HEAD` now points to another branch (the default branch was renamed
/// on the remote), makes it the trunk: branches whose parent was the old trunk are
/// re-parented onto the new one. Does nothing if the new branch was not fetched or
/// is tracked itself. Returns `(old, new)` when the trunk changed.
fn follow_remote_head(ctx: &Ctx, st: &mut State) -> Result<Option<(String, String)>> {
    let git = &ctx.git;
    let Some((remote, head)) = git.remote_head()? else {
        return Ok(None);
    };
    if remote != st.remote
        || head == st.trunk
        || st.branches.contains_key(&head)
        || !git.ref_exists(&format!("refs/remotes/{remote}/{head}"))?
    {
        return Ok(None);
    }
    let old = st.trunk.clone();
    rename_trunk(st, &old, &head);
    Ok(Some((old, head)))
}

/// Whether `fast_forward_trunk` would move the local trunk branch: it is behind the
/// fetched one and not checked out in another worktree.
fn can_fast_forward(ctx: &Ctx, st: &State, remote_tip: &str) -> Result<bool> {
    let git = &ctx.git;
    let Some(local_tip) = git.rev_parse(&format!("refs/heads/{}", st.trunk))? else {
        return Ok(false);
    };
    if local_tip == remote_tip || !git.is_ancestor(&local_tip, remote_tip)? {
        return Ok(false);
    }
    Ok(git.current_branch()?.as_deref() == Some(st.trunk.as_str())
        || !git
            .worktrees()?
            .iter()
            .any(|w| w.branch.as_ref() == Some(&st.trunk)))
}

/// Moves the local trunk branch to the fetched one when that is a fast-forward, so
/// that `ls` and `restack` see the same trunk as `sync`. Returns whether it moved.
fn fast_forward_trunk(ctx: &Ctx, st: &State, remote_tip: &str) -> Result<bool> {
    if !can_fast_forward(ctx, st, remote_tip)? {
        return Ok(false);
    }
    let git = &ctx.git;
    if git.current_branch()?.as_deref() == Some(st.trunk.as_str()) {
        git.run(&["merge", "-q", "--ff-only", remote_tip])?;
    } else {
        let local_ref = format!("refs/heads/{}", st.trunk);
        git.run(&["update-ref", &local_ref, remote_tip])?;
    }
    Ok(true)
}

/// The merge request of a branch: by cached IID, else the open one, else a merged one.
fn find_mr(ctx: &Ctx, cached: Option<u32>, name: &str) -> Result<Option<Mr>> {
    match open_mr(ctx, cached, name)? {
        Some(mr) => Ok(Some(mr)),
        None if cached.is_some() => Ok(None),
        None => ctx.glab.merged_mr_for_branch(name),
    }
}

fn open_mr(ctx: &Ctx, cached: Option<u32>, name: &str) -> Result<Option<Mr>> {
    match cached {
        Some(iid) => ctx.glab.mr_view(iid).map(Some),
        None => match ctx.glab.mr_for_branch(name)? {
            Some(found) => ctx.glab.mr_view(found.iid).map(Some),
            None => Ok(None),
        },
    }
}

/// The MR of a branch that has to be retargeted and the branch it should target.
/// Caches the MR number in `st`. `Err` is a warning for the user.
pub fn retarget_of(
    ctx: &Ctx,
    st: &mut State,
    name: &str,
) -> std::result::Result<Option<(u32, String)>, String> {
    let Some(br) = st.branches.get(name).cloned() else {
        return Ok(None);
    };
    let mr = match open_mr(ctx, br.mr, name) {
        Ok(Some(mr)) => mr,
        Ok(None) => return Ok(None),
        Err(e) => return Err(format!("cannot look up the MR of `{name}`: {e}")),
    };
    if let Some(b) = st.branches.get_mut(name) {
        b.mr = Some(mr.iid);
    }
    let retarget = mr.state == "opened" && mr.target_branch != br.parent;
    Ok(retarget.then_some((mr.iid, br.parent)))
}

/// What happens to the git branch of a merged branch.
pub enum Disposal {
    /// It never existed locally, there is nothing to delete.
    Gone,
    /// It stays, for this reason.
    Keep(String),
    Delete,
}

/// `parent`: the branch to switch to if the merged one is checked out here.
pub fn disposal(ctx: &Ctx, st: &State, name: &str, parent: &str) -> Result<Disposal> {
    let git = &ctx.git;
    if !git.ref_exists(&format!("refs/heads/{name}"))? {
        return Ok(Disposal::Gone);
    }
    let worktrees = git.worktrees()?;
    let elsewhere = |branch: &str| {
        worktrees
            .iter()
            .find(|w| !w.current && w.branch.as_deref() == Some(branch))
    };
    if let Some(other) = elsewhere(name) {
        let mut why = format!("checked out in another worktree {}", other.path.display());
        if !other.exists() {
            why.push_str(", which is gone: run `git worktree prune`");
        }
        return Ok(Disposal::Keep(why));
    }
    // git refuses to switch to a branch that another worktree has
    if git.current_branch()?.as_deref() == Some(name)
        && elsewhere(parent).is_some()
        && (parent != st.trunk || git.ref_exists(&format!("refs/heads/{parent}"))?)
    {
        return Ok(Disposal::Keep(cannot_switch(parent)));
    }
    Ok(Disposal::Delete)
}

fn cannot_switch(parent: &str) -> String {
    format!("cannot switch away to `{parent}`")
}

/// Last steps once everything is rebased: retarget MRs, delete merged branches.
/// Problems here do not undo the finished rebase, they are reported as warnings.
pub fn finish(ctx: &Ctx, st: &mut State, op: &Op) -> Result<Out> {
    let git = &ctx.git;
    let mut warnings = op.sync.warnings.clone();

    let mut retargeted = Vec::new();
    for name in &op.sync.scope {
        let (iid, target) = match retarget_of(ctx, st, name) {
            Ok(Some(found)) => found,
            Ok(None) => continue,
            Err(warning) => {
                warnings.push(warning);
                continue;
            }
        };
        match ctx.glab.mr_set_target(iid, &target) {
            Ok(()) => retargeted.push((name.clone(), iid, target)),
            Err(e) => warnings.push(format!("cannot retarget MR !{iid}: {e}")),
        }
    }

    let mut deleted = Vec::new();
    let mut not_deleted: Vec<(String, String)> = Vec::new();
    for (name, parent) in &op.sync.merged {
        match disposal(ctx, st, name, parent)? {
            Disposal::Gone => continue,
            Disposal::Keep(why) => {
                not_deleted.push((name.clone(), why));
                continue;
            }
            Disposal::Delete => {}
        }
        if git.current_branch()?.as_deref() == Some(name) {
            let switched =
                if *parent == st.trunk && !git.ref_exists(&format!("refs/heads/{parent}"))? {
                    git.output(&["switch", "-q", "--detach", &remote_trunk_ref(st)])
                } else {
                    git.output(&["switch", "-q", parent])
                };
            if !matches!(&switched, Ok(o) if o.status.success()) {
                not_deleted.push((name.clone(), cannot_switch(parent)));
                continue;
            }
        }
        match git.run(&["branch", "-D", name]) {
            Ok(_) => deleted.push(name.clone()),
            Err(e) => not_deleted.push((name.clone(), e.to_string())),
        }
    }
    ctx.store.save(st)?;

    let branches = unpushed_after(git, st, op)?;
    let pushed = push_branches(ctx, st, op, &branches)?;
    let push = push_command(st, &branches).filter(|_| !pushed);
    let merged: Vec<&String> = op.sync.merged.iter().map(|(b, _)| b).collect();
    let changed = op.sync.trunk_updated
        || op.sync.trunk_changed.is_some()
        || !merged.is_empty()
        || !op.rewritten.is_empty()
        || !op.updated.is_empty()
        || !op.sync.reparented.is_empty()
        || !retargeted.is_empty();

    let mut lines: Vec<String> = Vec::new();
    if !changed && warnings.is_empty() {
        lines.push("up to date: nothing merged, nothing to rebase or retarget".into());
    }
    if let Some((old, new)) = &op.sync.trunk_changed {
        lines.push(format!("trunk changed: `{old}` -> `{new}`"));
    }
    if op.sync.trunk_updated {
        lines.push(format!("fast-forwarded `{}`", st.trunk));
    }
    if !deleted.is_empty() {
        lines.push(format!("merged, deleted: {}", deleted.join(", ")));
    }
    for (b, why) in &not_deleted {
        lines.push(format!("merged, NOT deleted: {b} ({why})"));
    }
    for (b, p) in &op.sync.reparented {
        lines.push(format!("re-parented `{b}` onto `{p}`"));
    }
    if !op.rewritten.is_empty() {
        lines.push(format!("rewritten: {}", op.rewritten.join(", ")));
    }
    if !op.updated.is_empty() {
        lines.push(format!(
            "base updated without rewriting: {}",
            op.updated.join(", ")
        ));
    }
    lines.extend(elsewhere_lines(op));
    for (b, iid, target) in &retargeted {
        lines.push(format!("retargeted !{iid} (`{b}`) to `{target}`"));
    }
    for w in &warnings {
        lines.push(format!("warning: {w}"));
    }
    if pushed {
        lines.push(format!("pushed: {}", branches.join(", ")));
    } else if let Some(p) = &push {
        lines.push(format!("push with: {p}"));
    }

    Ok(Out::new(
        json!({
            "status": if changed { "synced" } else { "up_to_date" },
            "operation": "sync",
            "trunk_updated": op.sync.trunk_updated,
            "trunk_changed": op.sync.trunk_changed
                .as_ref()
                .map(|(old, new)| json!({ "from": old, "to": new })),
            "merged": merged,
            "deleted": deleted,
            "not_deleted": not_deleted
                .iter()
                .map(|(b, why)| json!({ "branch": b, "reason": why }))
                .collect::<Vec<_>>(),
            "reparented": op.sync.reparented
                .iter()
                .map(|(b, p)| json!({ "branch": b, "parent": p }))
                .collect::<Vec<_>>(),
            "rewritten": op.rewritten,
            "updated": op.updated,
            "rebased_in_worktrees": elsewhere_json(op),
            "retargeted": retargeted
                .iter()
                .map(|(b, iid, t)| json!({ "branch": b, "mr": iid, "target": t }))
                .collect::<Vec<_>>(),
            "warnings": warnings,
            "push": push,
            "pushed": if pushed { json!(branches) } else { json!([]) },
        }),
        lines.join("\n"),
    ))
}
