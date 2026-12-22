//! Shared repo builders and glab payloads.

use crate::common::Repo;

pub fn names(v: &serde_json::Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect()
}

/// main -> feat-a (2 commits) -> feat-b (1 commit), checked out on feat-b.
pub fn chain() -> Repo {
    let r = Repo::new();
    r.branch("feat-a", 2);
    r.branch("feat-b", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r
}

/// main(f) -> feat-a (f=a) -> feat-b (f=b) -> feat-c (g), amended feat-a so that
/// feat-b conflicts. Checked out on feat-b.
pub fn conflicting() -> Repo {
    let r = Repo::new();
    r.write_commit("f", "base\n", "add f");
    r.branch("feat-a", 0);
    r.write_commit("f", "a\n", "a changes f");
    r.branch("feat-b", 0);
    r.write_commit("f", "b\n", "b changes f");
    r.branch("feat-c", 0);
    r.write_commit("g", "c\n", "c adds g");
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.gsmr_ok(&["track", "feat-c", "--parent", "feat-b"]);
    r.git(&["switch", "-q", "feat-a"]);
    std::fs::write(r.path().join("f"), "a2\n").unwrap();
    r.git(&["commit", "-q", "-a", "--amend", "-m", "a changes f again"]);
    r.git(&["switch", "-q", "feat-b"]);
    r
}

/// f conflicts in feat-b (and feat-c has 2 commits touching f and g).
pub fn conflicting_extra_commit() -> Repo {
    let r = Repo::new();
    r.write_commit("f", "base\n", "add f");
    r.branch("feat-a", 0);
    r.write_commit("f", "a\n", "a changes f");
    r.branch("feat-b", 0);
    r.write_commit("f", "b\n", "b changes f");
    r.write_commit("g", "b2\n", "b adds g");
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r.git(&["switch", "-q", "feat-a"]);
    std::fs::write(r.path().join("f"), "a2\n").unwrap();
    r.git(&["commit", "-q", "-a", "--amend", "-m", "a again"]);
    r.git(&["switch", "-q", "feat-b"]);
    r
}

pub fn mr_json(iid: u32, state: &str, source: &str, target: &str) -> String {
    format!(
        r#"{{"iid":{iid},"state":"{state}","source_branch":"{source}","target_branch":"{target}"}}"#
    )
}

pub fn fake_mr(r: &Repo, iid: u32, state: &str, source: &str, target: &str) {
    let mut m = mr_json(iid, state, source, target);
    // GitLab reports the head commit of the source branch
    if !r.git(&["branch", "--list", source]).is_empty() {
        m = m.replace("}", &format!(r#","sha":"{}"}}"#, r.rev(source)));
    }
    r.fake_mr_list(source, &format!("[{m}]"));
    r.fake_mr_view(iid, &m);
}

pub fn mr_full(iid: u32, source: &str, target: &str, extra: &str) -> String {
    format!(
        r#"{{"iid":{iid},"state":"opened","source_branch":"{source}","target_branch":"{target}",
        "draft":false,"detailed_merge_status":"mergeable","head_pipeline":{{"status":"success"}}{extra}}}"#
    )
}

pub fn glab_stack() -> Repo {
    let r = Repo::new().with_glab();
    r.branch("feat-a", 1);
    r.branch("feat-b", 1);
    r
}

/// main -> feat-a (1) -> feat-b (1); on feat-b.
pub fn short_chain() -> Repo {
    let r = Repo::new();
    r.branch("feat-a", 1);
    r.branch("feat-b", 1);
    r.gsmr_ok(&["track", "feat-a", "--parent", "main"]);
    r.gsmr_ok(&["track", "feat-b", "--parent", "feat-a"]);
    r
}
