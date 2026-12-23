use crate::common::Repo;
use crate::fixtures::*;

/// Subjects of the commits in `gsmr base <branch>`..`<branch>`, newest first.
fn own(r: &Repo, branch: &str) -> Vec<String> {
    let base = r.gsmr_ok(&["base", branch])["base"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(base.len(), 40);
    r.git(&["log", "--format=%s", &format!("{base}..{branch}")])
        .lines()
        .map(String::from)
        .collect()
}

#[test]
fn parent_and_base_of_the_current_and_a_named_branch() {
    let r = chain();
    let v = r.gsmr_ok(&["parent"]);
    assert_eq!(v["branch"], "feat-b");
    assert_eq!(v["parent"], "feat-a");
    assert_eq!(r.gsmr_ok(&["parent", "feat-a"])["parent"], "main");
    assert_eq!(r.gsmr_ok(&["base"])["base"], r.rev("feat-a"));
    // the middle of a stack: not the merge base with the trunk
    r.git(&["switch", "-q", "feat-a"]);
    r.branch("feat-m", 0);
    assert_eq!(own(&r, "feat-b"), ["feat-b 0"]);
    assert_eq!(own(&r, "feat-a"), ["feat-a 1", "feat-a 0"]);
}

#[test]
fn text_output_is_exactly_one_line() {
    let r = chain();
    let (code, out, err) = r.text(&["parent"]);
    assert_eq!((code, out.as_str(), err.as_str()), (0, "feat-a\n", ""));
    let (code, out, err) = r.text(&["base", "feat-b"]);
    assert_eq!(code, 0);
    assert_eq!(out, format!("{}\n", r.rev("feat-a")));
    assert_eq!(err, "");
}

#[test]
fn errors_and_detached_head() {
    let r = chain();
    assert_eq!(r.gsmr_err(&["parent", "main"]), "is_trunk");
    assert_eq!(r.gsmr_err(&["base", "main"]), "is_trunk");
    assert_eq!(r.gsmr_err(&["parent", "nope"]), "not_tracked");
    r.git(&["switch", "-q", "--detach"]);
    for command in ["parent", "base"] {
        let (code, v) = r.gsmr(&[command]);
        assert_eq!(code, 1);
        let message = v["error"]["message"].as_str().unwrap();
        assert!(message.contains("pass the branch name"), "{message}");
    }
    assert_eq!(r.gsmr_ok(&["parent", "feat-b"])["parent"], "feat-a");
}

#[test]
fn parent_works_for_a_branch_missing_in_git_and_base_does_not() {
    let r = chain();
    r.git(&["switch", "-q", "main"]);
    r.git(&["branch", "-q", "-D", "feat-b"]);
    assert_eq!(r.gsmr_ok(&["parent", "feat-b"])["parent"], "feat-a");
    assert_eq!(r.gsmr_err(&["base", "feat-b"]), "branch_not_found");
}

#[test]
fn work_while_an_operation_is_stopped_and_change_nothing() {
    let r = conflicting();
    assert_eq!(r.gsmr_code(&["restack"]), 2);
    let state = std::fs::read_to_string(r.state_path()).unwrap();
    let lock = r.hold_lock();
    assert_eq!(r.gsmr_ok(&["parent", "feat-c"])["parent"], "feat-b");
    assert_eq!(own(&r, "feat-c"), ["c adds g"]);
    drop(lock);
    assert_eq!(std::fs::read_to_string(r.state_path()).unwrap(), state);
}

#[test]
fn base_follows_a_branch_moved_by_hand() {
    let r = chain();
    r.git(&["switch", "-q", "main"]);
    r.commit("main moves");
    r.git(&["rebase", "-q", "--onto", "main", "feat-a", "feat-b"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "main", "--base", "feat-b~1"]);
    r.git(&["rebase", "-q", "--onto", "main~1", "main", "feat-b"]);
    assert_eq!(own(&r, "feat-b"), ["feat-b 0"]);
}

#[test]
fn base_of_a_branch_moved_onto_a_parent_that_has_moved_on() {
    let r = chain();
    r.git(&["switch", "-q", "feat-a"]);
    r.commit("a more");
    r.git(&["rebase", "-q", "feat-a", "feat-b"]);
    r.git(&["switch", "-q", "feat-a"]);
    r.commit("a even more");
    // the stored base is older than what `feat-b` now shares with `feat-a`
    assert_eq!(own(&r, "feat-b"), ["feat-b 0"]);
}

#[test]
fn base_after_the_parent_was_amended() {
    let r = chain();
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    assert_eq!(own(&r, "feat-b"), ["feat-b 0"]);
}

#[test]
fn base_uses_the_remote_trunk_when_the_local_one_lags() {
    let r = Repo::new().with_origin();
    r.branch("feat-a", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    let up = r.upstream();
    up.write_commit("u", "u\n", "upstream work");
    up.git(&["push", "-q", "origin", "main"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["rebase", "-q", "origin/main", "feat-a"]);
    assert_eq!(r.gsmr_ok(&["base"])["base"], r.rev("origin/main"));
    assert_eq!(own(&r, "feat-a"), ["feat-a 0"]);
}

#[test]
fn base_is_recovered_from_the_reflog_or_reported_lost() {
    let r = chain();
    let old_a = r.rev("feat-a");
    r.git(&["switch", "-q", "feat-a"]);
    r.amend("amended");
    let lose = |r: &Repo| {
        let mut st = r.state_json();
        st["branches"]["feat-b"]["base"] = "0".repeat(40).into();
        std::fs::write(r.state_path(), st.to_string()).unwrap();
    };
    lose(&r);
    assert_eq!(r.gsmr_ok(&["base", "feat-b"])["base"], old_a);
    assert_eq!(own(&r, "feat-b"), ["feat-b 0"]);
    r.git(&["reflog", "expire", "--expire=all", "--all"]);
    assert_eq!(r.gsmr_err(&["base", "feat-b"]), "base_lost");
}
