//! Dynamic shell completion end to end (bash protocol of clap_complete).

use crate::common::Repo;

/// Candidates without flags (an empty word also offers `--json`, `--help`).
fn complete(r: &Repo, words: &[&str]) -> Vec<String> {
    complete_all(r, words)
        .into_iter()
        .filter(|l| !l.starts_with('-'))
        .collect()
}

fn complete_all(r: &Repo, words: &[&str]) -> Vec<String> {
    let mut args = vec!["--".to_string(), "gsmr".to_string()];
    args.extend(words.iter().map(|w| w.to_string()));
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .args(&args)
        .current_dir(r.path())
        .env("COMPLETE", "bash")
        .env("_CLAP_COMPLETE_INDEX", words.len().to_string())
        .env("_CLAP_IFS", "\n")
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(String::from)
        .collect()
}

fn repo() -> Repo {
    let r = Repo::new();
    r.branch("feat/CCT-1-auth", 1);
    r.branch("feat/CCT-2-pay", 1);
    r.branch("other", 1);
    r.gsmr_ok(&["track", "feat/CCT-1-auth", "--parent", "main"]);
    r
}

#[test]
fn subcommands_are_completed() {
    let r = Repo::new();
    let c = complete(&r, &["tr"]);
    assert_eq!(c, ["track"]);
    let c = complete(&r, &["re"]);
    assert_eq!(c, ["restack"]);
    let c = complete(&r, &[""]);
    for cmd in [
        "track",
        "untrack",
        "ls",
        "restack",
        "sync",
        "continue",
        "abort",
        "completions",
    ] {
        assert!(c.iter().any(|x| x == cmd), "{cmd} missing in {c:?}");
    }
}

#[test]
fn flags_are_completed() {
    let r = Repo::new();
    let c = complete_all(&r, &["ls", "--"]);
    assert!(c.contains(&"--remote".to_string()), "{c:?}");
    assert!(c.contains(&"--all".to_string()), "{c:?}");
    let c = complete_all(&r, &["track", "x", "--"]);
    assert!(
        c.contains(&"--parent".to_string()) && c.contains(&"--base".to_string()),
        "{c:?}"
    );
}

#[test]
fn track_completes_local_branches_without_trunk() {
    let r = repo();
    let c = complete(&r, &["track", ""]);
    assert!(!c.contains(&"main".to_string()), "{c:?}");
    for b in ["feat/CCT-1-auth", "feat/CCT-2-pay", "other"] {
        assert!(c.contains(&b.to_string()), "{b} missing in {c:?}");
    }
}

#[test]
fn track_fuzzy_matches_ticket_number() {
    let r = repo();
    assert_eq!(complete(&r, &["track", "CCT-2"]), ["feat/CCT-2-pay"]);
    assert_eq!(complete(&r, &["track", "pay"]), ["feat/CCT-2-pay"]);
}

#[test]
fn untrack_completes_only_tracked_branches() {
    let r = repo();
    assert_eq!(complete(&r, &["untrack", ""]), ["feat/CCT-1-auth"]);
    assert!(complete(&r, &["untrack", "zzz"]).is_empty());
}

#[test]
fn parent_completes_trunk_and_tracked() {
    let r = repo();
    assert_eq!(
        complete(&r, &["track", "other", "--parent", ""]),
        ["main", "feat/CCT-1-auth"]
    );
    assert_eq!(
        complete(&r, &["track", "other", "--parent", "ma"]),
        ["main"]
    );
}

#[test]
fn completion_outside_repo_yields_nothing_and_does_not_fail() {
    let dir = tempfile::tempdir().unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gsmr"))
        .args(["--", "gsmr", "track", ""])
        .current_dir(dir.path())
        .env("GIT_CEILING_DIRECTORIES", dir.path().parent().unwrap())
        .env("COMPLETE", "bash")
        .env("_CLAP_COMPLETE_INDEX", "2")
        .env("_CLAP_IFS", "\n")
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.lines().all(|l| l.starts_with('-')), "{s}");
}

#[test]
fn completion_survives_corrupt_state() {
    let r = repo();
    std::fs::write(r.state_path(), "junk").unwrap();
    assert!(complete(&r, &["untrack", ""]).is_empty());
}

#[test]
fn completes_branch_names() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    r.branch("feat-b", 1);
    r.branch("other", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    assert_eq!(complete(&r, &["track", "f"]), ["feat-a", "feat-b"]);
    assert_eq!(complete(&r, &["untrack", ""]), ["feat-a"]);
    assert_eq!(
        complete(&r, &["track", "feat-b", "--parent", ""]),
        ["main", "feat-a"]
    );
}

#[test]
fn parent_and_base_complete_tracked_branches() {
    for command in ["parent", "base"] {
        let r = crate::fixtures::chain();
        assert_eq!(complete(&r, &["gsmr", command, ""]), ["feat-a", "feat-b"]);
    }
}

#[test]
fn restack_completes_tracked_branches() {
    let r = crate::fixtures::chain();
    assert_eq!(complete(&r, &["gsmr", "restack", ""]), ["feat-a", "feat-b"]);
}
