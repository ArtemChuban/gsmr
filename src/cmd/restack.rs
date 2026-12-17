use serde_json::{Value, json};

use super::{Ctx, short};
use crate::error::{Error, Result};
use crate::git::Git;
use crate::graph;
use crate::output::Out;
use crate::state::{Current, Op, State};

const REBASE: [&str; 3] = ["-c", "rebase.updateRefs=false", "rebase"];

pub fn run(ctx: &Ctx, all: bool, push: bool) -> Result<Out> {
    ctx.require_idle_and_clean()?;
    let _lock = ctx.store.lock()?;
    let mut st = ctx.load()?;
    let git = &ctx.git;

    let original = git.current_branch()?;
    let queue = select_scope(&st, all, &original, "restack")?;
    let mut op = Op {
        operation: "restack".into(),
        original,
        original_sha: git.run(&["rev-parse", "HEAD"])?,
        current: None,
        queue,
        rewritten: vec![],
        updated: vec![],
        push,
        sync: Default::default(),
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
            out
        }
        Err(e) => {
            // fail without leaving the user on a random branch
            restore_original(&ctx.git, op);
            let _ = ctx.store.clear_op();
            Err(e)
        }
    }
}

/// Pushes the rewritten branches if `--push` was given. Returns whether it pushed.
pub fn push_rewritten(ctx: &Ctx, st: &State, op: &Op) -> Result<bool> {
    if !op.push || op.rewritten.is_empty() {
        return Ok(false);
    }
    let mut args = vec!["push", "--force-with-lease", st.remote.as_str()];
    args.extend(op.rewritten.iter().map(String::as_str));
    ctx.git.run(&args).map_err(|e| {
        Error::GitFailed(format!(
            "branches were rewritten, but the push failed ({e}); retry with: {}",
            push_command(st, &op.rewritten).unwrap_or_default()
        ))
    })?;
    Ok(true)
}

fn finish_restack(ctx: &Ctx, st: &State, op: &Op) -> Result<Out> {
    let mut out = finished(st, op);
    if push_rewritten(ctx, st, op)? {
        out.json["pushed"] = json!(op.rewritten);
        out.json["push"] = Value::Null;
        if let Some(i) = out.text.rfind("push with: ") {
            out.text.truncate(i);
        }
        out.text
            .push_str(&format!("pushed: {}", op.rewritten.join(", ")));
    }
    Ok(out)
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
            "git push --force-with-lease {} {}",
            st.remote,
            branches.join(" ")
        )
    })
}

pub fn finished(st: &State, op: &Op) -> Out {
    let push = push_command(st, &op.rewritten);
    let changed = !op.rewritten.is_empty() || !op.updated.is_empty();
    let mut text = String::new();
    if !changed {
        text.push_str("nothing to restack: all branches are aligned");
    } else {
        if !op.rewritten.is_empty() {
            text.push_str(&format!("rewritten: {}\n", op.rewritten.join(", ")));
        }
        if !op.updated.is_empty() {
            text.push_str(&format!(
                "base updated without rewriting: {}\n",
                op.updated.join(", ")
            ));
        }
        if let Some(p) = &push {
            text.push_str(&format!("push with: {p}"));
        }
    }
    Out::new(
        json!({
            "status": if changed { "restacked" } else { "up_to_date" },
            "operation": op.operation,
            "rewritten": op.rewritten,
            "updated": op.updated,
            "push": push,
            "pushed": [],
        }),
        text,
    )
}

/// Describes the stopped rebase (exit 2) and persists `op.json`.
pub fn conflict_out(ctx: &Ctx, op: &Op) -> Result<Out> {
    ctx.store.save_op(op)?;
    let git = &ctx.git;
    let cur = op.current.as_ref().expect("conflict has a current branch");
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
        "conflict while rebasing `{}` onto `{}`\n",
        cur.branch, cur.onto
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

/// `remote_trunk`: branches on the trunk are aligned with `<remote>/<trunk>` (sync)
/// instead of the local trunk branch.
fn align(ctx: &Ctx, st: &mut State, name: &str, remote_trunk: bool) -> Result<Aligned> {
    let git = &ctx.git;
    let Some(br) = st.branches.get(name).cloned() else {
        return Err(Error::NotTracked(name.to_string()));
    };
    let bref = format!("refs/heads/{name}");
    let tip = git
        .rev_parse(&bref)?
        .ok_or_else(|| Error::BranchNotFound(name.to_string()))?;
    let pref = if remote_trunk && br.parent == st.trunk {
        remote_trunk_ref(st)
    } else {
        st.branch_ref(git, &br.parent)?
            .ok_or_else(|| Error::BranchNotFound(br.parent.clone()))?
    };
    let ptip = git
        .rev_parse(&pref)?
        .ok_or_else(|| Error::BranchNotFound(br.parent.clone()))?;

    if ptip == br.base {
        return Ok(Aligned::Nothing);
    }
    // the branch was moved onto the parent by hand
    if git.is_ancestor(&ptip, &tip)? {
        set_base(st, name, &ptip);
        return Ok(Aligned::Updated);
    }
    let base = if git.is_ancestor(&br.base, &tip)? {
        br.base.clone()
    } else {
        recover_base(git, &pref, &tip)?.ok_or_else(|| Error::BaseLost {
            branch: name.to_string(),
            parent: br.parent.clone(),
        })?
    };

    ensure_not_in_other_worktree(git, name)?;
    let mut args: Vec<&str> = REBASE.to_vec();
    args.extend(["--onto", &ptip, &base, name]);
    let out = git.output(&args)?;
    if out.status.success() {
        set_base(st, name, &ptip);
        let new_tip = git.rev_parse(&bref)?;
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
    use crate::state::Branch;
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
            "git push --force-with-lease upstream a b"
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
        let o = finished(&st(), &op(&[], &[]));
        assert_eq!(o.json["status"], "up_to_date");
        assert!(o.json["push"].is_null());
        assert!(o.text.contains("nothing to restack"));
        assert_eq!(o.exit, 0);
    }

    #[test]
    fn finished_reports_rewritten_and_updated() {
        let o = finished(&st(), &op(&["a", "b"], &["c"]));
        assert_eq!(o.json["status"], "restacked");
        assert_eq!(o.json["push"], "git push --force-with-lease upstream a b");
        assert!(o.text.contains("rewritten: a, b"));
        assert!(o.text.contains("base updated without rewriting: c"));
        assert!(o.text.contains("push with:"));
    }

    #[test]
    fn finished_with_only_updated_has_no_push() {
        let o = finished(&st(), &op(&[], &["c"]));
        assert_eq!(o.json["status"], "restacked");
        assert!(o.json["push"].is_null());
        assert!(!o.text.contains("push with"));
    }
}
