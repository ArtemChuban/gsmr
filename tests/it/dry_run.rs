use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::common::Repo;
use crate::fixtures::*;

/// Everything a dry run must leave as it was.
fn snapshot(r: &Repo, glab: bool) -> String {
    let refs = r.git(&[
        "for-each-ref",
        "--format=%(refname) %(objectname)",
        "refs/heads",
        "refs/tags",
    ]);
    let head = r.git(&["rev-parse", "--symbolic-full-name", "HEAD"]);
    let status = r.git(&["status", "--porcelain"]);
    let worktrees = r.git(&["worktree", "list", "--porcelain"]);
    let state = std::fs::read_to_string(r.state_path()).unwrap();
    let op = r.path().join(".git/gsmr/op.json").exists();
    let writes: Vec<String> = if glab {
        r.glab_calls()
            .into_iter()
            .filter(|c| !c.starts_with("mr list") && !c.starts_with("mr view"))
            .collect()
    } else {
        vec![]
    };
    format!("{refs}\n{head}\n{status}\n{worktrees}\n{state}\n{op}\n{writes:?}")
}

fn set(v: &Value) -> BTreeSet<String> {
    names(v).into_iter().collect()
}

/// Branches of the plan with the given action.
fn planned(v: &Value, action: &str) -> BTreeSet<String> {
    v["plan"]["branches"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["action"] == action)
        .map(|b| b["branch"].as_str().unwrap().to_string())
        .collect()
}

/// Runs the command as a dry run, checks that it changed nothing, then runs it for
/// real and compares the branches.
fn plan_matches_run(r: &Repo, args: &[&str], glab: bool) -> (Value, Value) {
    let before = snapshot(r, glab);
    let dry: Vec<&str> = args.iter().copied().chain(["--dry-run"]).collect();
    let plan = r.gsmr_ok(&dry);
    assert_eq!(snapshot(r, glab), before, "the dry run changed something");
    assert_eq!(plan["dry_run"], true);
    for field in ["rewritten", "updated", "pushed", "deleted"] {
        assert!(plan.get(field).is_none(), "{field}: {plan}");
    }
    let run = r.gsmr_ok(args);
    let mut touched = set(&run["rewritten"]);
    touched.extend(set(&run["updated"]));
    let mut expected = planned(&plan, "rebase");
    expected.extend(planned(&plan, "update_base"));
    assert_eq!(touched, expected, "{plan}\n{run}");
    assert!(set(&run["rewritten"]).is_subset(&planned(&plan, "rebase")));
    (plan, run)
}

#[test]
fn restack_plan_of_a_stack_with_an_amended_parent() {
    let r = chain();
    r.git(&["switch", "-q", "feat-b"]);
    r.branch("feat-c", 2);
    r.gsmr_ok(&["track", "feat-c", "--parent", "feat-b"]);
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    let (plan, _) = plan_matches_run(&r, &["restack"], false);
    assert_eq!(plan["status"], "planned");
    assert_eq!(plan["operation"], "restack");
    let top = r.git(&["rev-parse", "--show-toplevel"]);
    assert_eq!(
        plan["plan"]["branches"],
        json!([
            {"branch": "feat-b", "action": "rebase", "onto": "feat-a", "commits": 1, "worktree": top},
            {"branch": "feat-c", "action": "rebase", "onto": "feat-b", "commits": 2, "worktree": top},
        ])
    );
    assert_eq!(
        plan["plan"]["push"],
        json!({"branches": ["feat-b", "feat-c"], "will_push": false})
    );
    let again = r.gsmr_ok(&["restack", "--dry-run", "--push"]);
    assert_eq!(again["status"], "up_to_date");
    assert_eq!(again["plan"]["branches"], json!([]));
    assert_eq!(
        again["plan"]["push"],
        json!({"branches": [], "will_push": true})
    );
}

#[test]
fn restack_plan_names_a_new_base_and_what_to_push() {
    let r = Repo::new().with_origin();
    r.branch("feat-a", 1);
    r.branch("feat-b", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.git(&["push", "-q", "origin", "feat-a", "feat-b"]);
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    r.git(&["rebase", "-q", "--onto", "feat-a", "feat-b~1", "feat-b"]);
    r.git(&["switch", "-q", "feat-a"]);
    let (plan, run) = plan_matches_run(&r, &["restack", "--push"], false);
    assert_eq!(planned(&plan, "update_base"), ["feat-b".to_string()].into());
    assert_eq!(plan["plan"]["push"]["will_push"], true);
    assert_eq!(set(&plan["plan"]["push"]["branches"]), set(&run["pushed"]));
}

#[test]
fn text_output_of_a_plan() {
    let r = chain();
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    let (code, out, _) = r.text(&["restack", "--dry-run"]);
    assert_eq!(code, 0);
    assert!(
        out.contains("would rebase `feat-b` onto `feat-a` (1 commit)"),
        "{out}"
    );
    assert!(
        out.contains("to push yourself afterwards: git push"),
        "{out}"
    );
    assert!(out.contains("conflicts are not predicted"), "{out}");
    assert!(out.contains("nothing was changed"), "{out}");
}

#[test]
fn a_dry_run_fails_like_the_real_one() {
    let same = |r: &Repo, args: &[&str]| {
        let code = r.gsmr_err(args);
        let dry: Vec<&str> = args.iter().copied().chain(["--dry-run"]).collect();
        assert_eq!(r.gsmr_err(&dry), code);
        code
    };
    let r = chain();
    r.write_commit("f", "1\n", "add f");
    std::fs::write(r.path().join("f"), "2\n").unwrap();
    assert_eq!(same(&r, &["restack"]), "dirty_worktree");
    r.git(&["checkout", "-q", "f"]);

    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    let dir = tempfile::tempdir().unwrap();
    let other = dir.path().join("wt");
    r.git(&["worktree", "add", "-q", other.to_str().unwrap(), "feat-b"]);
    std::fs::write(other.join("f"), "2\n").unwrap();
    assert_eq!(same(&r, &["restack"]), "branch_in_other_worktree");
    r.git(&["worktree", "remove", "--force", other.to_str().unwrap()]);

    let mut st = r.state_json();
    st["branches"]["feat-b"]["base"] = "0".repeat(40).into();
    std::fs::write(r.state_path(), st.to_string()).unwrap();
    r.git(&["reflog", "expire", "--expire=all", "--all"]);
    assert_eq!(same(&r, &["restack"]), "base_lost");

    let r = conflicting();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    assert_eq!(same(&r, &["restack"]), "operation_in_progress");
}

/// `origin` with a stack `main -> feat-a -> feat-b -> feat-c`, pushed, on feat-c.
fn remote_stack() -> Repo {
    let r = Repo::new().with_glab().with_origin();
    let mut parent = "main";
    for name in ["feat-a", "feat-b", "feat-c"] {
        r.git(&["switch", "-q", "-c", name]);
        r.write_commit(name, "x\n", name);
        r.gsmr_ok(&["track", name, "--parent", parent]);
        parent = name;
    }
    r.git(&["push", "-q", "origin", "feat-a", "feat-b", "feat-c"]);
    r
}

fn squash_merge(r: &Repo, branch: &str) {
    let up = r.upstream();
    up.git(&["merge", "-q", "--squash", &format!("origin/{branch}")]);
    up.git(&["commit", "-q", "-m", "squashed"]);
    up.git(&["tag", "v1"]);
    up.git(&["push", "-q", "origin", "main", "v1"]);
}

fn sync_extras_match(plan: &Value, run: &Value) {
    let p = &plan["plan"];
    assert_eq!(p["merged"], run["merged"]);
    assert_eq!(p["delete"], run["deleted"]);
    assert_eq!(p["keep"], run["not_deleted"]);
    assert_eq!(p["reparent"], run["reparented"]);
    assert_eq!(p["retarget"], run["retargeted"]);
    assert_eq!(p["warnings"], run["warnings"]);
    assert_eq!(p["trunk_updated"], run["trunk_updated"]);
    assert_eq!(p["trunk_changed"], run["trunk_changed"]);
}

#[test]
fn sync_plan_after_a_squash_merge() {
    let r = remote_stack();
    fake_mr(&r, 1, "merged", "feat-a", "main");
    fake_mr(&r, 2, "opened", "feat-b", "feat-a");
    squash_merge(&r, "feat-a");
    let (plan, run) = plan_matches_run(&r, &["sync"], true);
    sync_extras_match(&plan, &run);
    assert_eq!(plan["operation"], "sync");
    assert_eq!(plan["status"], "planned");
    assert_eq!(plan["plan"]["delete"], json!(["feat-a"]));
    assert_eq!(plan["plan"]["trunk_updated"], true);
    assert_eq!(
        plan["plan"]["retarget"],
        json!([{"branch": "feat-b", "mr": 2, "target": "main"}])
    );
    assert_eq!(
        set(&plan["plan"]["push"]["branches"]),
        ["feat-b", "feat-c"].map(String::from).into()
    );
}

#[test]
fn sync_plan_keeps_a_branch_with_work_after_the_merge() {
    let r = remote_stack();
    fake_mr(&r, 1, "merged", "feat-a", "main");
    squash_merge(&r, "feat-a");
    r.git(&["switch", "-q", "feat-a"]);
    r.write_commit("later", "x\n", "after the merge");
    r.git(&["switch", "-q", "feat-c"]);
    let (plan, run) = plan_matches_run(&r, &["sync"], true);
    sync_extras_match(&plan, &run);
    assert_eq!(plan["plan"]["merged"], json!([]));
    assert_eq!(plan["plan"]["warnings"].as_array().unwrap().len(), 1);
}

#[test]
fn sync_plan_of_a_retarget_only() {
    let r = remote_stack();
    fake_mr(&r, 2, "opened", "feat-b", "main");
    let (plan, run) = plan_matches_run(&r, &["sync"], true);
    sync_extras_match(&plan, &run);
    assert_eq!(plan["status"], "planned");
    assert_eq!(plan["plan"]["branches"], json!([]));
    assert_eq!(
        plan["plan"]["retarget"],
        json!([{"branch": "feat-b", "mr": 2, "target": "feat-a"}])
    );
}

#[test]
fn sync_plan_keeps_merged_branches_that_cannot_be_left() {
    // checked out in another worktree
    let r = remote_stack();
    fake_mr(&r, 1, "merged", "feat-a", "main");
    squash_merge(&r, "feat-a");
    let dir = tempfile::tempdir().unwrap();
    let other = dir.path().join("wt");
    r.git(&["worktree", "add", "-q", other.to_str().unwrap(), "feat-a"]);
    let (plan, run) = plan_matches_run(&r, &["sync"], true);
    sync_extras_match(&plan, &run);
    assert_eq!(plan["plan"]["delete"], json!([]));
    assert_eq!(plan["plan"]["keep"][0]["branch"], "feat-a");

    // checked out here, and its parent in another worktree
    let r = remote_stack();
    fake_mr(&r, 2, "merged", "feat-b", "feat-a");
    r.git(&["switch", "-q", "feat-b"]);
    let other = dir.path().join("wt2");
    r.git(&["worktree", "add", "-q", other.to_str().unwrap(), "feat-a"]);
    let (plan, run) = plan_matches_run(&r, &["sync"], true);
    sync_extras_match(&plan, &run);
    assert_eq!(
        plan["plan"]["keep"],
        json!([{"branch": "feat-b", "reason": "cannot switch away to `feat-a`"}])
    );
}

#[test]
fn sync_dry_run_does_not_save_a_renamed_trunk() {
    let r = remote_stack();
    let up = r.upstream();
    up.git(&["push", "-q", "origin", "main:develop"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["remote", "set-head", "origin", "develop"]);
    let (plan, run) = plan_matches_run(&r, &["sync"], true);
    sync_extras_match(&plan, &run);
    assert_eq!(
        plan["plan"]["trunk_changed"],
        json!({"from": "main", "to": "develop"})
    );
}

#[test]
fn a_sync_dry_run_fails_like_the_real_one() {
    let same = |r: &Repo| {
        let code = r.gsmr_err(&["sync"]);
        assert_eq!(r.gsmr_err(&["sync", "--dry-run"]), code);
        code
    };
    let r = remote_stack();
    std::fs::write(r.path().join("feat-c"), "changed\n").unwrap();
    assert_eq!(same(&r), "dirty_worktree");
    r.git(&["checkout", "-q", "--", "feat-c"]);
    r.git(&["switch", "-q", "main"]);
    assert_eq!(same(&r), "not_tracked");
    r.git(&["switch", "-q", "feat-c"]);
    r.fake_mr_list("feat-a", "not json");
    assert_eq!(same(&r), "glab_failed");
}
