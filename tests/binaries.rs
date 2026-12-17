//! `GSMR_GIT` / `GSMR_GLAB` overrides and tool failures.
mod common;

use common::Repo;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;

#[test]
fn missing_git_binary_is_git_failed() {
    let r = Repo::new();
    let (code, out, _) = r.raw(&["ls", "--json"], &[("GSMR_GIT", "/nonexistent/git")]);
    assert_eq!(code, 1);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["error"]["code"], "git_failed");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("cannot run git")
    );
}

#[test]
fn git_wrapper_is_used_for_every_call() {
    let r = Repo::new();
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    let p = dir.path().join("git");
    std::fs::write(
        &p,
        format!(
            "#!/bin/sh\necho \"$*\" >> {}\nexec git \"$@\"\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    // the wrapper itself calls `git` from PATH, not itself
    let (code, _, _) = r.raw(&["ls", "--json"], &[("GSMR_GIT", p.to_str().unwrap())]);
    assert_eq!(code, 0);
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(
        calls.contains("rev-parse --path-format=absolute --git-common-dir"),
        "{calls}"
    );
}

#[test]
fn git_runs_with_c_locale_and_no_editor() {
    let r = Repo::new();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("env");
    let p = dir.path().join("git");
    std::fs::write(
        &p,
        format!(
            "#!/bin/sh\necho \"$LC_ALL|$GIT_EDITOR|$GIT_SEQUENCE_EDITOR\" > {}\nexec git \"$@\"\n",
            out.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    r.raw(
        &["ls"],
        &[("GSMR_GIT", p.to_str().unwrap()), ("LC_ALL", "ru_RU.UTF-8")],
    );
    assert_eq!(std::fs::read_to_string(&out).unwrap().trim(), "C|true|true");
}

#[test]
fn glab_runs_without_color_prompts_or_update_checks() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("env");
    let p = dir.path().join("glab");
    std::fs::write(
        &p,
        format!(
            "#!/bin/sh\necho \"$NO_COLOR|$NO_PROMPT|$GLAB_CHECK_UPDATE\" > {}\necho '[]'\n",
            out.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, _, _) = r.raw(
        &["track", "feat-a", "--json"],
        &[("GSMR_GLAB", p.to_str().unwrap())],
    );
    assert_eq!(code, 1); // no MR -> parent_required
    assert_eq!(std::fs::read_to_string(&out).unwrap().trim(), "1|1|false");
}

#[test]
fn glab_failure_message_includes_stderr() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("glab");
    std::fs::write(&p, "#!/bin/sh\necho 'token expired' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, out, _) = r.raw(
        &["track", "feat-a", "--json"],
        &[("GSMR_GLAB", p.to_str().unwrap())],
    );
    assert_eq!(code, 1);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["error"]["code"], "glab_failed");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("token expired")
    );
    assert!(
        v["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("glab auth status")
    );
}

#[test]
fn glab_is_not_needed_for_local_commands() {
    let r = Repo::new();
    r.branch("feat-a", 1);
    let env = [("GSMR_GLAB", "/nonexistent/glab")];
    for args in [
        vec!["track", "feat-a", "--parent", "main", "--json"],
        vec!["ls", "--json"],
        vec!["restack", "--json"],
        vec!["untrack", "feat-a", "--json"],
    ] {
        let (code, out, _) = r.raw(&args, &env);
        assert_eq!(code, 0, "{args:?}: {out}");
    }
}
