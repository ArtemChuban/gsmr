//! `--dry-run` of `restack` and `sync`: reports what the same functions that drive the
//! real run have decided. Nothing is saved.

use serde_json::{Value, json};

use super::restack::{self, Step, push_command, unpushed};
use super::sync::{self, Disposal, disposal, retarget_of};
use super::{Ctx, short};
use crate::error::Result;
use crate::output::Out;
use crate::state::State;

/// The part of a plan `restack` and `sync` have in common.
struct Rebases {
    json: Vec<Value>,
    lines: Vec<String>,
    /// Branches that would have to be pushed afterwards.
    push: Vec<String>,
    rebase: bool,
}

fn rebases(ctx: &Ctx, st: &State, queue: &[String], steps: &[(String, Step)]) -> Result<Rebases> {
    let git = &ctx.git;
    let mut json = Vec::new();
    let mut lines = Vec::new();
    let mut rebased: Vec<&str> = Vec::new();
    for (name, step) in steps {
        match step {
            Step::Nothing => {}
            Step::Moved(base) => {
                let onto = &st.branches[name].parent;
                json.push(json!({ "branch": name, "action": "update_base", "onto": onto }));
                lines.push(format!(
                    "would only record the new base of `{name}` ({} of `{onto}`)",
                    short(base)
                ));
            }
            Step::Rebase(cur, base) => {
                let commits = git.count_commits(base, &format!("refs/heads/{name}"))?;
                let worktree = cur.worktree.as_ref().expect("set by the plan");
                json.push(json!({
                    "branch": name,
                    "action": "rebase",
                    "onto": cur.onto,
                    "commits": commits,
                    "worktree": worktree,
                }));
                lines.push(format!(
                    "would rebase `{name}` onto `{}` ({commits} {}) in {}",
                    cur.onto,
                    if commits == 1 { "commit" } else { "commits" },
                    worktree.display()
                ));
                rebased.push(name);
            }
        }
    }
    // what differs from the remote already, plus what the rebases are going to change
    let pending = unpushed(git, st, queue, &[])?;
    let push = queue
        .iter()
        .filter(|n| rebased.contains(&n.as_str()) || pending.contains(n))
        .cloned()
        .collect();
    Ok(Rebases {
        json,
        lines,
        push,
        rebase: !rebased.is_empty(),
    })
}

pub fn restack(ctx: &Ctx, st: &State, prepared: &restack::Prepared, push: bool) -> Result<Out> {
    let r = rebases(ctx, st, &prepared.queue, &prepared.steps)?;
    let changes = !r.json.is_empty() || !r.push.is_empty();
    let mut lines = r.lines;
    if !changes {
        lines.push("nothing to restack: all branches are aligned".into());
    }
    lines.extend(push_line(st, &r.push, push));
    Ok(out(
        "restack",
        changes,
        json!({
            "branches": r.json,
            "push": { "branches": r.push, "will_push": push },
        }),
        lines,
        r.rebase,
    ))
}

/// `st` is the state as `sync::prepare` left it: the way it is going to be.
pub fn sync(ctx: &Ctx, st: &mut State, prepared: &sync::Prepared, push: bool) -> Result<Out> {
    let data = &prepared.sync;
    let r = rebases(ctx, st, &data.scope, &prepared.steps)?;

    let mut warnings = data.warnings.clone();
    let mut retarget = Vec::new();
    for name in &data.scope {
        match retarget_of(ctx, st, name) {
            Ok(Some((iid, target))) => retarget.push((name, iid, target)),
            Ok(None) => {}
            Err(warning) => warnings.push(warning),
        }
    }

    let merged: Vec<&String> = data.merged.iter().map(|(b, _)| b).collect();
    let mut delete = Vec::new();
    let mut keep = Vec::new();
    for (name, parent) in &data.merged {
        match disposal(ctx, st, name, parent)? {
            Disposal::Gone => {}
            Disposal::Keep(why) => keep.push((name, why)),
            Disposal::Delete => delete.push(name),
        }
    }

    let changes = !r.json.is_empty()
        || !r.push.is_empty()
        || data.trunk_updated
        || data.trunk_changed.is_some()
        || !merged.is_empty()
        || !data.reparented.is_empty()
        || !retarget.is_empty();

    let mut lines = Vec::new();
    if !changes && warnings.is_empty() {
        lines.push("up to date: nothing merged, nothing to rebase or retarget".into());
    }
    if let Some((old, new)) = &data.trunk_changed {
        lines.push(format!("trunk would change: `{old}` -> `{new}`"));
    }
    if data.trunk_updated {
        lines.push(format!("would fast-forward `{}`", st.trunk));
    }
    if !delete.is_empty() {
        let names: Vec<&str> = delete.iter().map(|b| b.as_str()).collect();
        lines.push(format!("merged, would be deleted: {}", names.join(", ")));
    }
    for (b, why) in &keep {
        lines.push(format!("merged, would NOT be deleted: {b} ({why})"));
    }
    for (b, p) in &data.reparented {
        lines.push(format!("would re-parent `{b}` onto `{p}`"));
    }
    lines.extend(r.lines);
    for (b, iid, target) in &retarget {
        lines.push(format!("would retarget !{iid} (`{b}`) to `{target}`"));
    }
    for w in &warnings {
        lines.push(format!("warning: {w}"));
    }
    lines.extend(push_line(st, &r.push, push));

    Ok(out(
        "sync",
        changes,
        json!({
            "branches": r.json,
            "push": { "branches": r.push, "will_push": push },
            "trunk_updated": data.trunk_updated,
            "trunk_changed": data.trunk_changed
                .as_ref()
                .map(|(old, new)| json!({ "from": old, "to": new })),
            "merged": merged,
            "delete": delete,
            "keep": keep
                .iter()
                .map(|(b, why)| json!({ "branch": b, "reason": why }))
                .collect::<Vec<_>>(),
            "reparent": data.reparented
                .iter()
                .map(|(b, p)| json!({ "branch": b, "parent": p }))
                .collect::<Vec<_>>(),
            "retarget": retarget
                .iter()
                .map(|(b, iid, t)| json!({ "branch": b, "mr": iid, "target": t }))
                .collect::<Vec<_>>(),
            "warnings": warnings,
        }),
        lines,
        r.rebase,
    ))
}

fn push_line(st: &State, branches: &[String], push: bool) -> Option<String> {
    let command = push_command(st, branches)?;
    Some(if push {
        format!("would push: {}", branches.join(", "))
    } else {
        format!("to push yourself afterwards: {command}")
    })
}

fn out(operation: &str, changes: bool, plan: Value, mut lines: Vec<String>, rebase: bool) -> Out {
    if rebase {
        lines.push("conflicts are not predicted: a rebase may still stop on one".into());
    }
    lines.push("dry run: nothing was changed".into());
    Out::new(
        json!({
            "dry_run": true,
            "operation": operation,
            "status": if changes { "planned" } else { "up_to_date" },
            "plan": plan,
        }),
        lines.join("\n"),
    )
}
