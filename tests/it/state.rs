//! State file, lock and worktree sharing.

use crate::fixtures::chain;
use serde_json::Value;

#[test]
fn stale_lock_blocks_writers_with_state_error() {
    let r = chain();
    std::fs::write(r.path().join(".git/gsmr/state.lock"), "").unwrap();
    assert_eq!(r.gsmr_err(&["untrack", "feat-b"]), "state_error");
    assert_eq!(
        r.gsmr_err(&["track", "feat-b", "--parent", "main"]),
        "state_error"
    );
    // readers don't need the lock
    r.gsmr_ok(&["ls"]);
    std::fs::remove_file(r.path().join(".git/gsmr/state.lock")).unwrap();
    r.gsmr_ok(&["untrack", "feat-b"]);
}

#[test]
fn lock_file_is_removed_after_each_command() {
    let r = chain();
    r.gsmr_ok(&["restack"]);
    assert!(!r.path().join(".git/gsmr/state.lock").exists());
    let _ = r.gsmr_err(&["untrack", "feat-a"]); // has children
    assert!(!r.path().join(".git/gsmr/state.lock").exists());
}

#[test]
fn corrupt_and_future_state_are_errors() {
    let r = chain();
    let good = std::fs::read_to_string(r.state_path()).unwrap();
    std::fs::write(
        r.state_path(),
        good.replace("\"version\": 1", "\"version\": 2"),
    )
    .unwrap();
    assert_eq!(r.gsmr_err(&["ls"]), "state_error");
    std::fs::write(r.state_path(), "[]").unwrap();
    assert_eq!(r.gsmr_err(&["ls"]), "state_error");
    std::fs::write(r.state_path(), good).unwrap();
    r.gsmr_ok(&["ls"]);
}

#[test]
fn state_file_format_is_stable() {
    let r = chain();
    let st = r.state_json();
    assert_eq!(st["version"], 1);
    assert_eq!(st["trunk"], "main");
    assert_eq!(st["remote"], "origin");
    assert_eq!(st["branches"]["feat-b"]["parent"], "feat-a");
    assert_eq!(st["branches"]["feat-a"]["base"], r.rev("main"));
    assert!(st["branches"]["feat-a"].get("mr").is_none());
}

#[test]
fn state_is_shared_between_worktrees() {
    let r = chain();
    let wt = tempfile::tempdir().unwrap();
    let path = wt.path().join("wt");
    r.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "wt-branch",
        path.to_str().unwrap(),
        "main",
    ]);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .args(["ls", "--all", "--json"])
        .current_dir(&path)
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["tree"][0]["name"], "feat-a");
}

#[test]
fn state_lives_in_common_dir() {
    let r = chain();
    assert!(r.path().join(".git/gsmr/state.json").exists());
    assert!(!r.path().join(".git/gsmr/state.lock").exists());
}
