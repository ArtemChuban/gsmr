use std::collections::HashSet;

use serde_json::{Value, json};

use super::{Ctx, short};
use crate::error::{Error, Result};
use crate::git::Git;
use crate::graph;
use crate::output::Out;
use crate::state::{Branch, Current, Op, State, SyncData};

const REBASE: [&str; 3] = ["-c", "rebase.updateRefs=false", "rebase"];

/// The lease alone does not protect commits of others that were already fetched
/// (`sync` fetches first); `--force-if-includes` does.
const PUSH_FLAGS: [&str; 2] = ["--force-with-lease", "--force-if-includes"];

pub fn run(ctx: &Ctx, all: bool, push: bool) -> Result<Out> {
    ctx.require_idle_and_clean()?;
    let _lock = ctx.store.lock()?;
    let mut st = ctx.load()?;
    let git = &ctx.git;

    let original = git.current_branch()?;
    let queue = select_scope(&st, all, &original, "restack")?;
    preflight(ctx, &st, &queue, false)?;
    let mut op = Op {
        operation: "restack".into(),
        original,
        original_sha: git.run(&["rev-parse", "HEAD"])?,
        worktree: Some(git.toplevel()?),
        current: None,
        sync: SyncData {
            scope: queue.clone(),
            ..Default::default()
        },
        queue,
        rewritten: vec![],
        updated: vec![],
        push,
    };
    drive(ctx, &mut st, &mut op)
}

/// Branches a command works on: everything, or the stack of the current branch.
pub fn select_scope(
    st: &State,
    all: bool,
    current: &Option<String>,
    command: &str,
) -> Result<Vec<String>> {
    if all {
        return Ok(graph::all_ordered(st));
    }
    let cur = current.clone().ok_or_else(|| {
        Error::GitFailed(format!(
            "HEAD is detached: switch to a branch or use `gsmr {command} --all`"
        ))
    })?;
    if !st.branches.contains_key(&cur) {
        return Err(Error::NotTracked(cur));
    }
    Ok(graph::stack_of(st, &cur))
}

/// Aligns the queued branches one by one. Stops with a conflict `Out` (exit 2)
/// and leaves `op.json` behind; otherwise finishes and removes it.
pub fn drive(ctx: &Ctx, st: &mut State, op: &mut Op) -> Result<Out> {
    match drive_inner(ctx, st, op) {
        Ok(Some(conflict)) => Ok(conflict),
        Ok(None) => {
            restore_original(&ctx.git, op);
            let out = if op.operation == "sync" {
                super::sync::finish(ctx, st, op)
            } else {
                finish_restack(ctx, st, op)
            };
            ctx.store.clear_op()?;
            out.map_err(|e| partial(&ctx.git, op, e))
        }
        Err(e) => {
            // fail without leaving the user on a random branch
            restore_original(&ctx.git, op);
            let _ = ctx.store.clear_op();
            Err(partial(&ctx.git, op, e))
        }
    }
}

/// Adds what was already done to an error that stopped the operation midway.
fn partial(git: &Git, op: &Op, e: Error) -> Error {
    let merged_not_deleted: Vec<String> = op
        .sync
        .merged
        .iter()
        .map(|(b, _)| b.clone())
        .filter(|b| git.ref_exists(&format!("refs/heads/{b}")).unwrap_or(false))
        .collect();
    if op.rewritten.is_empty() && merged_not_deleted.is_empty() {
        return e;
    }
    Error::Partial {
        source: Box::new(e),
        rewritten: op.rewritten.clone(),
        merged_not_deleted,
    }
}

/// Branches to push after the operation: the rewritten ones and those already on the
/// remote whose local version has something new (e.g. an amended parent). Without the
/// latter the MRs of their children would show foreign commits.
pub fn unpushed(git: &Git, st: &State, op: &Op) -> Result<Vec<String>> {
    // `op.json` of older versions has no scope for `restack`
    let scope = if op.sync.scope.is_empty() {
        &op.rewritten
    } else {
        &op.sync.scope
    };
    let mut out = Vec::new();
    for name in scope {
        let Some(tip) = git.rev_parse(&format!("refs/heads/{name}"))? else {
            continue;
        };
        let rewritten = op.rewritten.contains(name);
        let needed = match git.rev_parse(&format!("refs/remotes/{}/{name}", st.remote))? {
            None => rewritten,
            Some(remote) => remote != tip && (rewritten || !git.is_ancestor(&tip, &remote)?),
        };
        if needed {
            out.push(name.clone());
        }
    }
    Ok(out)
}

/// Pushes the branches if `--push` was given. Returns whether it pushed.
pub fn push_branches(ctx: &Ctx, st: &State, op: &Op, branches: &[String]) -> Result<bool> {
    if !op.push || branches.is_empty() {
        return Ok(false);
    }
    let mut args = vec!["push"];
    args.extend(PUSH_FLAGS);
    args.push(&st.remote);
    args.extend(branches.iter().map(String::as_str));
    ctx.git.run(&args).map_err(|e| {
        Error::GitFailed(format!(
            "everything is done locally, but the push failed ({e}); if a branch was rejected, \
             somebody else has pushed to it: integrate their commits first; then retry with: {}",
            push_command(st, branches).unwrap_or_default()
        ))
    })?;
    Ok(true)
}

fn finish_restack(ctx: &Ctx, st: &State, op: &Op) -> Result<Out> {
    let branches = unpushed(&ctx.git, st, op)?;
    let pushed = push_branches(ctx, st, op, &branches)?;
    Ok(finished(st, op, &branches, pushed))
}

fn drive_inner(ctx: &Ctx, st: &mut State, op: &mut Op) -> Result<Option<Out>> {
    while let Some(name) = op.queue.first().cloned() {
        op.queue.remove(0);
        match align(ctx, st, &name, op.operation == "sync")? {
            Aligned::Nothing => {}
            Aligned::Updated => op.updated.push(name),
            Aligned::Rewritten => op.rewritten.push(name),
            Aligned::Conflict(cur) => {
                op.current = Some(cur);
                return conflict_out(ctx, op).map(Some);
            }
        }
        ctx.store.save(st)?;
    }
    Ok(None)
}

pub fn restore_original(git: &Git, op: &Op) {
    let r = match &op.original {
        Some(b) if git.current_branch().ok().flatten().as_deref() == Some(b) => return,
        Some(b) => git.output(&["switch", "-q", b]),
        None => git.output(&["switch", "-q", "--detach", &op.original_sha]),
    };
    let _ = r;
}

pub fn push_command(st: &State, branches: &[String]) -> Option<String> {
    (!branches.is_empty()).then(|| {
        format!(
            "git push {} {} {}",
            PUSH_FLAGS.join(" "),
            st.remote,
            branches.join(" ")
        )
    })
}

fn finished(st: &State, op: &Op, branches: &[String], pushed: bool) -> Out {
    let push = push_command(st, branches).filter(|_| !pushed);
    let changed = !op.rewritten.is_empty() || !op.updated.is_empty();
    let mut lines: Vec<String> = Vec::new();
    if !changed {
        lines.push("nothing to restack: all branches are aligned".into());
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
    if pushed {
        lines.push(format!("pushed: {}", branches.join(", ")));
    } else if let Some(p) = &push {
        lines.push(format!("push with: {p}"));
    }
    Out::new(
        json!({
            "status": if changed { "restacked" } else { "up_to_date" },
            "operation": op.operation,
            "rewritten": op.rewritten,
            "updated": op.updated,
            "push": push,
            "pushed": if pushed { json!(branches) } else { json!([]) },
        }),
        lines.join("\n"),
    )
}

/// Describes the stopped rebase (exit 2) and persists `op.json`.
pub fn conflict_out(ctx: &Ctx, op: &Op) -> Result<Out> {
    ctx.store.save_op(op)?;
    let cur = op.current.as_ref().expect("conflict has a current branch");
    let worktree = cur.worktree.as_ref().expect("set when the rebase started");
    let git = ctx.git.at(worktree);
    let files = git.conflicted_files()?;
    let commit = match git.rev_parse("REBASE_HEAD")? {
        Some(sha) => {
            let subject = git.run(&["log", "-1", "--format=%s", &sha])?;
            json!({ "sha": sha, "subject": subject })
        }
        None => Value::Null,
    };
    let next = "resolve conflicts, `git add` the files, then run `gsmr continue` (or `gsmr abort`)";
    let mut text = format!(
        "conflict while rebasing `{}` onto `{}`\nworktree: {}\n",
        cur.branch,
        cur.onto,
        worktree.display()
    );
    if let Some(sha) = commit["sha"].as_str() {
        text.push_str(&format!(
            "commit: {} {}\n",
            short(sha),
            commit["subject"].as_str().unwrap_or("")
        ));
    }
    if !files.is_empty() {
        text.push_str(&format!("files:\n  {}\n", files.join("\n  ")));
    }
    if !op.queue.is_empty() {
        text.push_str(&format!("remaining: {}\n", op.queue.join(", ")));
    }
    text.push_str(next);
    Ok(Out {
        json: json!({
            "ok": false,
            "status": "conflict",
            "operation": op.operation,
            "branch": cur.branch,
            "onto": cur.onto,
            "worktree": worktree,
            "commit": commit,
            "files": files,
            "remaining": op.queue,
            "next": next,
        }),
        text,
        exit: 2,
    })
}

enum Aligned {
    Nothing,
    /// Only `base` changed, the branch was not rewritten.
    Updated,
    Rewritten,
    Conflict(Current),
}

/// Finds everything that would stop the rebase of `queue` (other than conflicts)
/// before any branch is touched: missing branches, branches checked out in other
/// worktrees, lost bases. `queue` lists parents before children.
pub fn preflight(ctx: &Ctx, st: &State, queue: &[String], remote_trunk: bool) -> Result<()> {
    let git = &ctx.git;
    let mut moving: HashSet<&str> = HashSet::new();
    for name in queue {
        let t = tips(ctx, st, name, remote_trunk)?;
        let br = &st.branches[name];
        let moves = moving.contains(br.parent.as_str())
            || (t.parent != br.base && !git.is_ancestor(&t.parent, &t.branch)?);
        if moves {
            rebase_base(git, name, br, &t)?;
            ensure_not_in_other_worktree(git, name)?;
            moving.insert(name);
        }
    }
    Ok(())
}

struct Tips {
    branch: String,
    parent: String,
    parent_ref: String,
}

/// `remote_trunk`: branches on the trunk are aligned with `<remote>/<trunk>` (sync)
/// instead of the local trunk branch.
fn tips(ctx: &Ctx, st: &State, name: &str, remote_trunk: bool) -> Result<Tips> {
    let git = &ctx.git;
    let Some(br) = st.branches.get(name) else {
        return Err(Error::NotTracked(name.to_string()));
    };
    let branch = git
        .rev_parse(&format!("refs/heads/{name}"))?
        .ok_or_else(|| Error::BranchNotFound(name.to_string()))?;
    let parent_ref = if remote_trunk && br.parent == st.trunk {
        remote_trunk_ref(st)
    } else {
        st.branch_ref(git, &br.parent)?
            .ok_or_else(|| Error::BranchNotFound(br.parent.clone()))?
    };
    let parent = git
        .rev_parse(&parent_ref)?
        .ok_or_else(|| Error::BranchNotFound(br.parent.clone()))?;
    Ok(Tips {
        branch,
        parent,
        parent_ref,
    })
}

/// The commit after which the branch's own commits start.
fn rebase_base(git: &Git, name: &str, br: &Branch, t: &Tips) -> Result<String> {
    if git.is_ancestor(&br.base, &t.branch)? {
        return Ok(br.base.clone());
    }
    recover_base(git, &t.parent_ref, &t.branch)?.ok_or_else(|| Error::BaseLost {
        branch: name.to_string(),
        parent: br.parent.clone(),
    })
}

fn align(ctx: &Ctx, st: &mut State, name: &str, remote_trunk: bool) -> Result<Aligned> {
    let git = &ctx.git;
    let t = tips(ctx, st, name, remote_trunk)?;
    let br = st.branches[name].clone();
    let (tip, ptip) = (t.branch.clone(), t.parent.clone());

    if ptip == br.base {
        return Ok(Aligned::Nothing);
    }
    // the branch was moved onto the parent by hand
    if git.is_ancestor(&ptip, &tip)? {
        set_base(st, name, &ptip);
        return Ok(Aligned::Updated);
    }
    let base = rebase_base(git, name, &br, &t)?;
    ensure_not_in_other_worktree(git, name)?;
    let mut args: Vec<&str> = REBASE.to_vec();
    args.extend(["--onto", &ptip, &base, name]);
    let out = git.output(&args)?;
    if out.status.success() {
        set_base(st, name, &ptip);
        let new_tip = git.rev_parse(&format!("refs/heads/{name}"))?;
        return Ok(if new_tip.as_deref() == Some(&tip) {
            Aligned::Updated
        } else {
            Aligned::Rewritten
        });
    }
    if git.rebase_in_progress()? {
        return Ok(Aligned::Conflict(Current {
            branch: name.to_string(),
            onto: br.parent,
            onto_sha: ptip,
            old_tip: tip,
            worktree: Some(git.toplevel()?),
        }));
    }
    Err(Error::GitFailed(format!(
        "rebase of `{name}` failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    )))
}

pub fn remote_trunk_ref(st: &State) -> String {
    format!("refs/remotes/{}/{}", st.remote, st.trunk)
}

pub fn set_base(st: &mut State, name: &str, base: &str) {
    if let Some(b) = st.branches.get_mut(name) {
        b.base = base.to_string();
    }
}

/// Newest reflog entry of the parent that is an ancestor of the branch.
fn recover_base(git: &Git, parent_ref: &str, tip: &str) -> Result<Option<String>> {
    for sha in git.reflog(parent_ref)? {
        if git.is_ancestor(&sha, tip)? {
            return Ok(Some(sha));
        }
    }
    Ok(None)
}

fn ensure_not_in_other_worktree(git: &Git, name: &str) -> Result<()> {
    let here = git.toplevel()?;
    let here = here.canonicalize().unwrap_or(here);
    for (path, branch) in git.worktree_branches()? {
        let path = path.canonicalize().unwrap_or(path);
        if branch == name && path != here {
            return Err(Error::BranchInOtherWorktree(name.to_string()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn st() -> State {
        let mut branches = BTreeMap::new();
        for (n, p) in [("a", "main"), ("b", "a"), ("c", "b"), ("x", "main")] {
            branches.insert(
                n.to_string(),
                Branch {
                    parent: p.into(),
                    base: "0".into(),
                    mr: None,
                },
            );
        }
        State {
            version: 1,
            trunk: "main".into(),
            remote: "upstream".into(),
            branches,
        }
    }

    fn op(rewritten: &[&str], updated: &[&str]) -> Op {
        Op {
            operation: "restack".into(),
            original: None,
            original_sha: String::new(),
            worktree: None,
            current: None,
            queue: vec![],
            rewritten: rewritten.iter().map(|s| s.to_string()).collect(),
            updated: updated.iter().map(|s| s.to_string()).collect(),
            push: false,
            sync: Default::default(),
        }
    }

    #[test]
    fn push_command_lists_branches_with_remote() {
        let s = st();
        assert_eq!(push_command(&s, &[]), None);
        assert_eq!(
            push_command(&s, &["a".into(), "b".into()]).unwrap(),
            "git push --force-with-lease --force-if-includes upstream a b"
        );
    }

    #[test]
    fn remote_trunk_ref_uses_remote_and_trunk() {
        assert_eq!(remote_trunk_ref(&st()), "refs/remotes/upstream/main");
    }

    #[test]
    fn set_base_updates_only_known_branches() {
        let mut s = st();
        set_base(&mut s, "a", "deadbeef");
        assert_eq!(s.branches["a"].base, "deadbeef");
        set_base(&mut s, "ghost", "x");
        assert!(!s.branches.contains_key("ghost"));
    }

    #[test]
    fn select_scope_all_current_and_errors() {
        let s = st();
        assert_eq!(select_scope(&s, true, &None, "restack").unwrap().len(), 4);
        assert_eq!(
            select_scope(&s, false, &Some("b".into()), "restack").unwrap(),
            ["a", "b", "c"]
        );
        let e = select_scope(&s, false, &None, "sync").unwrap_err();
        assert_eq!(e.code(), "git_failed");
        assert!(e.to_string().contains("gsmr sync --all"), "{e}");
        let e = select_scope(&s, false, &Some("main".into()), "restack").unwrap_err();
        assert_eq!(e.code(), "not_tracked");
    }

    #[test]
    fn finished_reports_up_to_date() {
        let o = finished(&st(), &op(&[], &[]), &[], false);
        assert_eq!(o.json["status"], "up_to_date");
        assert!(o.json["push"].is_null());
        assert!(o.text.contains("nothing to restack"));
        assert_eq!(o.exit, 0);
    }

    #[test]
    fn finished_reports_rewritten_and_updated() {
        let o = finished(
            &st(),
            &op(&["a", "b"], &["c"]),
            &["a".into(), "b".into()],
            false,
        );
        assert_eq!(o.json["status"], "restacked");
        assert_eq!(
            o.json["push"],
            "git push --force-with-lease --force-if-includes upstream a b"
        );
        assert!(o.text.contains("rewritten: a, b"));
        assert!(o.text.contains("base updated without rewriting: c"));
        assert!(o.text.contains("push with:"));
    }

    #[test]
    fn finished_with_only_updated_has_no_push() {
        let o = finished(&st(), &op(&[], &["c"]), &[], false);
        assert_eq!(o.json["status"], "restacked");
        assert!(o.json["push"].is_null());
        assert!(!o.text.contains("push with"));
    }
}
