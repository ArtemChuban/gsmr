use std::collections::HashSet;
use std::path::PathBuf;

use serde_json::{Value, json};

use super::{Ctx, dry_run, short};
use crate::error::{Error, Result};
use crate::git::Git;
use crate::graph;
use crate::output::Out;
use crate::state::{Branch, Current, Op, State, SyncData};

const REBASE: [&str; 3] = ["-c", "rebase.updateRefs=false", "rebase"];

/// The lease alone does not protect commits of others that were already fetched
/// (`sync` fetches first); `--force-if-includes` does.
const PUSH_FLAGS: [&str; 2] = ["--force-with-lease", "--force-if-includes"];

pub fn run(ctx: &Ctx, branch: Option<String>, all: bool, push: bool, dry_run: bool) -> Result<Out> {
    let _lock = ctx.store.lock()?;
    ctx.require_idle_and_clean()?;
    let mut st = ctx.load()?;
    let git = &ctx.git;

    let prepared = prepare(ctx, &st, branch, all)?;
    if dry_run {
        return dry_run::restack(ctx, &st, &prepared, push);
    }
    let mut op = Op {
        operation: "restack".into(),
        original: prepared.original,
        original_sha: git.run(&["rev-parse", "HEAD"])?,
        worktree: Some(git.toplevel()?),
        current: None,
        sync: SyncData {
            scope: prepared.queue.clone(),
            ..Default::default()
        },
        queue: prepared.queue,
        rewritten: vec![],
        updated: vec![],
        push,
        elsewhere: vec![],
        running: true,
    };
    drive(ctx, &mut st, &mut op, false)
}

/// What `restack` is going to work on. Finding it out changes nothing.
pub struct Prepared {
    /// Branch of the current worktree (None: detached HEAD).
    pub original: Option<String>,
    /// Branches to align, parents before children.
    pub queue: Vec<String>,
    pub steps: Vec<(String, Step)>,
}

pub fn prepare(ctx: &Ctx, st: &State, branch: Option<String>, all: bool) -> Result<Prepared> {
    let original = ctx.git.current_branch()?;
    let queue = match branch {
        Some(name) => stack_of_named(st, name)?,
        None => select_scope(st, all, &original, "restack")?,
    };
    let steps = plan(ctx, st, &queue, false, None)?;
    Ok(Prepared {
        original,
        queue,
        steps,
    })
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
        // only `restack` takes a branch name
        let name = match command {
            "restack" => ", pass a branch name",
            _ => "",
        };
        Error::GitFailed(format!(
            "HEAD is detached: switch to a branch{name} or use `gsmr {command} --all`"
        ))
    })?;
    if !st.branches.contains_key(&cur) {
        return Err(Error::NotTracked(cur));
    }
    Ok(graph::stack_of(st, &cur))
}

/// The stack of a branch given by name.
fn stack_of_named(st: &State, name: String) -> Result<Vec<String>> {
    if name == st.trunk {
        return Err(Error::IsTrunk(name));
    }
    if !st.branches.contains_key(&name) {
        return Err(Error::NotTracked(name));
    }
    Ok(graph::stack_of(st, &name))
}

/// Journals the operation and aligns the queued branches one by one. Stops with a
/// conflict `Out` (exit 2) and leaves `op.json` behind; otherwise finishes and
/// removes it. `resumed`: the run that was doing this was interrupted; `op.json`
/// is then kept on errors too, since they may come from a git process it left behind.
pub fn drive(ctx: &Ctx, st: &mut State, op: &mut Op, resumed: bool) -> Result<Out> {
    // before the first change of a branch or of the state
    ctx.store.save_op(op)?;
    if op.operation == "sync" {
        super::sync::apply(ctx, st, &mut op.sync).inspect_err(|_| {
            if !resumed {
                let _ = ctx.store.clear_op();
            }
        })?;
    }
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
            if !resumed {
                let _ = ctx.store.clear_op();
            }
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
pub fn unpushed(
    git: &Git,
    st: &State,
    scope: &[String],
    rewritten: &[String],
) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for name in scope {
        let Some(tip) = git.rev_parse(&format!("refs/heads/{name}"))? else {
            continue;
        };
        let rewritten = rewritten.contains(name);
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

/// `unpushed` for a finished operation.
pub fn unpushed_after(git: &Git, st: &State, op: &Op) -> Result<Vec<String>> {
    // `op.json` of older versions has no scope for `restack`
    let scope = if op.sync.scope.is_empty() {
        &op.rewritten
    } else {
        &op.sync.scope
    };
    unpushed(git, st, scope, &op.rewritten)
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
    let branches = unpushed_after(&ctx.git, st, op)?;
    let pushed = push_branches(ctx, st, op, &branches)?;
    Ok(finished(st, op, &branches, pushed))
}

fn drive_inner(ctx: &Ctx, st: &mut State, op: &mut Op) -> Result<Option<Out>> {
    while let Some(name) = op.queue.first().cloned() {
        match step(ctx, st, &name, op.operation == "sync", false)? {
            Step::Nothing => {
                op.queue.remove(0);
            }
            Step::Moved(base) => {
                set_base(st, &name, &base);
                ctx.store.save(st)?;
                op.queue.remove(0);
                op.updated.push(name);
            }
            Step::Rebase(cur, base) => {
                op.queue.remove(0);
                op.current = Some(cur.clone());
                ctx.store.save_op(op)?;
                let git = ctx.git.at(cur.worktree.as_ref().expect("set by step"));
                let mut args: Vec<&str> = REBASE.to_vec();
                args.extend(["--onto", &cur.onto_sha, &base, &name]);
                let out = git.output(&args)?;
                if !out.status.success() {
                    if git.rebasing()?.is_some_and(|b| b.is_none_or(|b| b == name)) {
                        return conflict_out(ctx, op).map(Some);
                    }
                    return Err(Error::GitFailed(format!(
                        "rebase of `{name}` failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    )));
                }
                complete(ctx, st, op)?;
                continue;
            }
        }
        ctx.store.save_op(op)?;
    }
    Ok(None)
}

/// Records that the rebase of `op.current` is done. Safe to repeat after an
/// interruption at any point.
pub fn complete(ctx: &Ctx, st: &mut State, op: &mut Op) -> Result<()> {
    let Some(cur) = &op.current else {
        return Ok(());
    };
    set_base(st, &cur.branch, &cur.onto_sha);
    ctx.store.save(st)?;
    let new_tip = ctx.git.rev_parse(&format!("refs/heads/{}", cur.branch))?;
    let same = new_tip.as_deref() == Some(&cur.old_tip);
    if let Some(cur) = op.current.take() {
        if let Some(path) = cur.worktree.filter(|p| Some(p) != op.worktree.as_ref()) {
            op.elsewhere.push((cur.branch.clone(), path));
        }
        if same {
            op.updated.push(cur.branch);
        } else {
            op.rewritten.push(cur.branch);
        }
    }
    ctx.store.save_op(op)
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
    lines.extend(elsewhere_lines(op));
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
            "rebased_in_worktrees": elsewhere_json(op),
            "push": push,
            "pushed": if pushed { json!(branches) } else { json!([]) },
        }),
        lines.join("\n"),
    )
}

/// Describes the stopped rebase (exit 2) and persists `op.json`.
pub fn conflict_out(ctx: &Ctx, op: &mut Op) -> Result<Out> {
    op.running = false;
    ctx.store.save_op(op)?;
    // the conflict is in another worktree: do not leave this one on a random branch
    if op.current.as_ref().and_then(|c| c.worktree.as_ref()) != op.worktree.as_ref() {
        restore_original(&ctx.git, op);
    }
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

/// What it takes to align one branch.
pub enum Step {
    Nothing,
    /// Already sits on the parent, only `base` is outdated: this is the new one.
    Moved(String),
    /// Rebase, dropping everything up to the given old base.
    Rebase(Current, String),
}

/// What aligning `queue` takes, decided before any branch is touched. Fails on
/// everything that would stop the rebase (other than conflicts): missing branches,
/// other worktrees that cannot be rebased in, lost bases. `queue` lists parents
/// before children; `moved` is a branch outside of it that is being rebased.
pub fn plan(
    ctx: &Ctx,
    st: &State,
    queue: &[String],
    remote_trunk: bool,
    moved: Option<&str>,
) -> Result<Vec<(String, Step)>> {
    let mut moving: HashSet<&str> = moved.into_iter().collect();
    let mut steps = Vec::new();
    for name in queue {
        let parent_moves = st
            .branches
            .get(name)
            .is_some_and(|b| moving.contains(b.parent.as_str()));
        let step = step(ctx, st, name, remote_trunk, parent_moves)?;
        if matches!(step, Step::Rebase(..)) {
            moving.insert(name);
        }
        steps.push((name.clone(), step));
    }
    Ok(steps)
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

/// `parent_moves`: the parent is going to be rebased first, so the branch has to
/// follow it wherever the parent is now.
fn step(ctx: &Ctx, st: &State, name: &str, remote_trunk: bool, parent_moves: bool) -> Result<Step> {
    let git = &ctx.git;
    let t = tips(ctx, st, name, remote_trunk)?;
    let br = st.branches[name].clone();

    if !parent_moves {
        if t.parent == br.base {
            return Ok(Step::Nothing);
        }
        // the branch was moved onto the parent by hand
        if git.is_ancestor(&t.parent, &t.branch)? {
            return Ok(Step::Moved(t.parent));
        }
    }
    let base = rebase_base(git, name, &br, &t)?;
    let worktree = worktree_for(git, name)?;
    let cur = Current {
        branch: name.to_string(),
        onto: br.parent,
        onto_sha: t.parent,
        old_tip: t.branch,
        worktree: Some(worktree),
    };
    Ok(Step::Rebase(cur, base))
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
pub fn recover_base(git: &Git, parent_ref: &str, tip: &str) -> Result<Option<String>> {
    for sha in git.reflog(parent_ref)? {
        if git.is_ancestor(&sha, tip)? {
            return Ok(Some(sha));
        }
    }
    Ok(None)
}

/// The worktree to rebase the branch in: the one that has it checked out, if that
/// is possible, else the current one.
fn worktree_for(git: &Git, name: &str) -> Result<PathBuf> {
    let (here, others): (Vec<_>, Vec<_>) = git
        .worktrees()?
        .into_iter()
        .filter(|w| w.branch.as_deref() == Some(name))
        .partition(|w| w.current);
    let Some(other) = others.first() else {
        return git.toplevel();
    };
    let reason = if here.len() + others.len() > 1 {
        Some("it is checked out in several worktrees".to_string())
    } else if !other.exists() {
        Some("its directory is gone".to_string())
    } else if let Some(what) = other.unfinished() {
        Some(format!("{what} is in progress there"))
    } else if git.at(&other.path).is_dirty()? {
        Some("it has uncommitted changes".to_string())
    } else {
        None
    };
    match reason {
        None => Ok(other.path.clone()),
        Some(reason) => Err(Error::BranchInOtherWorktree {
            branch: name.to_string(),
            missing: !other.exists(),
            path: other.path.clone(),
            reason,
        }),
    }
}

/// `rebased_in_worktrees` of the JSON output.
pub fn elsewhere_json(op: &Op) -> Value {
    op.elsewhere
        .iter()
        .map(|(b, p)| json!({ "branch": b, "worktree": p }))
        .collect()
}

/// The same for the text output.
pub fn elsewhere_lines(op: &Op) -> impl Iterator<Item = String> {
    op.elsewhere
        .iter()
        .map(|(b, p)| format!("rebased `{b}` in worktree {}", p.display()))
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
            elsewhere: vec![],
            running: false,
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
