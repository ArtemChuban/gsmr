use std::collections::HashMap;

use serde::Serialize;
use serde_json::json;

use super::Ctx;
use crate::error::Result;
use crate::glab::Mr;
use crate::graph;
use crate::output::Out;
use crate::state::State;

#[derive(Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum Status {
    Ok,
    NeedsRestack,
    Missing,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::NeedsRestack => "needs-restack",
            Status::Missing => "missing",
        }
    }
}

#[derive(Serialize)]
struct Remote {
    state: String,
    draft: bool,
    merge_status: Option<String>,
    pipeline: Option<String>,
    target_branch: String,
    target_mismatch: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    web_url: Option<String>,
}

#[derive(Serialize)]
struct Node {
    name: String,
    parent: String,
    base: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    mr: Option<u32>,
    status: Status,
    commits: usize,
    current: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote: Option<Remote>,
    children: Vec<Node>,
}

/// Merge requests of the given branches, looked up in parallel. A cached IID is
/// viewed directly; otherwise the open MR of the source branch is searched.
fn fetch_remote(ctx: &Ctx, st: &State, names: &[String]) -> Result<HashMap<String, Mr>> {
    let results: Vec<(String, Result<Option<Mr>>)> = std::thread::scope(|s| {
        let handles: Vec<_> = names
            .iter()
            .map(|name| {
                let cached = st.branches[name].mr;
                s.spawn(move || {
                    let mr = match cached {
                        Some(iid) => ctx.glab.mr_view(iid).map(Some),
                        None => match ctx.glab.mr_for_branch(name) {
                            Ok(Some(found)) => ctx.glab.mr_view(found.iid).map(Some),
                            other => other,
                        },
                    };
                    (name.clone(), mr)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("glab thread"))
            .collect()
    });
    let mut found = HashMap::new();
    for (name, mr) in results {
        if let Some(mr) = mr? {
            found.insert(name, mr);
        }
    }
    Ok(found)
}

fn attach(nodes: &mut [Node], mrs: &HashMap<String, Mr>) {
    for n in nodes {
        if let Some(mr) = mrs.get(&n.name) {
            n.mr = Some(mr.iid);
            n.remote = Some(Remote {
                state: mr.state.clone(),
                draft: mr.draft,
                merge_status: mr.detailed_merge_status.clone(),
                pipeline: mr.head_pipeline.as_ref().map(|p| p.status.clone()),
                target_branch: mr.target_branch.clone(),
                target_mismatch: mr.state == "opened" && mr.target_branch != n.parent,
                web_url: mr.web_url.clone(),
            });
        }
        attach(&mut n.children, mrs);
    }
}

fn names(nodes: &[Node], out: &mut Vec<String>) {
    for n in nodes {
        if n.status != Status::Missing {
            out.push(n.name.clone());
        }
        names(&n.children, out);
    }
}

fn build(ctx: &Ctx, st: &State, name: &str, current: Option<&str>) -> Result<Node> {
    let b = &st.branches[name];
    let git = &ctx.git;
    let tip = git.rev_parse(&format!("refs/heads/{name}"))?;
    let (status, commits) = match &tip {
        None => (Status::Missing, 0),
        Some(tip) => {
            let parent_tip = match st.branch_ref(git, &b.parent)? {
                Some(r) => git.rev_parse(&r)?,
                None => None,
            };
            let status = if parent_tip.as_deref() == Some(b.base.as_str()) {
                Status::Ok
            } else {
                Status::NeedsRestack
            };
            (status, git.count_commits(&b.base, tip)?)
        }
    };
    let children = graph::children(st, name)
        .iter()
        .map(|c| build(ctx, st, c, current))
        .collect::<Result<_>>()?;
    Ok(Node {
        name: name.to_string(),
        parent: b.parent.clone(),
        base: b.base.clone(),
        mr: b.mr,
        status,
        commits,
        current: current == Some(name),
        remote: None,
        children,
    })
}

fn render(nodes: &[Node], prefix: &str, out: &mut String) {
    for (i, n) in nodes.iter().enumerate() {
        let last = i + 1 == nodes.len();
        out.push_str(prefix);
        out.push_str(if last { "└─ " } else { "├─ " });
        out.push_str(&n.name);
        if let Some(mr) = n.mr {
            out.push_str(&format!("  !{mr}"));
        }
        if n.status != Status::Missing {
            out.push_str(&format!(
                "  {} commit{}",
                n.commits,
                if n.commits == 1 { "" } else { "s" }
            ));
        }
        if n.status != Status::Ok {
            out.push_str(&format!("  {}", n.status.label()));
        }
        if let Some(r) = &n.remote {
            out.push_str(&format!("  [{}", r.state));
            if r.draft {
                out.push_str(", draft");
            }
            if let Some(ms) = &r.merge_status {
                out.push_str(&format!(", {ms}"));
            }
            if let Some(p) = &r.pipeline {
                out.push_str(&format!(", pipeline {p}"));
            }
            out.push(']');
            if r.target_mismatch {
                out.push_str(&format!("  target-mismatch (targets {})", r.target_branch));
            }
        }
        if n.current {
            out.push_str("   ← current");
        }
        out.push('\n');
        render(
            &n.children,
            &format!("{prefix}{}", if last { "   " } else { "│  " }),
            out,
        );
    }
}

pub fn run(ctx: &Ctx, all: bool, remote: bool) -> Result<Out> {
    let st = ctx.load()?;
    let current = ctx.git.current_branch()?;
    let roots = match current.as_deref().and_then(|c| graph::root_of(&st, c)) {
        Some(root) if !all => vec![root],
        _ => graph::children(&st, &st.trunk),
    };
    let mut tree = roots
        .iter()
        .map(|r| build(ctx, &st, r, current.as_deref()))
        .collect::<Result<Vec<_>>>()?;

    if remote {
        let mut listed = Vec::new();
        names(&tree, &mut listed);
        let mrs = fetch_remote(ctx, &st, &listed)?;
        attach(&mut tree, &mrs);
        cache_mrs(ctx, &mrs)?;
    }

    let mut text = format!("{}\n", st.trunk);
    render(&tree, "", &mut text);
    if tree.is_empty() {
        text.push_str(
            "(no tracked branches; start with `gsmr track <branch> --parent <parent>`)\n",
        );
    }
    Ok(Out::new(
        json!({ "trunk": st.trunk, "current": current, "tree": tree }),
        text,
    ))
}

/// Remembers the MR numbers found by a remote lookup.
fn cache_mrs(ctx: &Ctx, mrs: &HashMap<String, Mr>) -> Result<()> {
    let _lock = ctx.store.lock()?;
    let mut st = ctx.load()?;
    let mut changed = false;
    for (name, mr) in mrs {
        if let Some(b) = st.branches.get_mut(name)
            && b.mr != Some(mr.iid)
        {
            b.mr = Some(mr.iid);
            changed = true;
        }
    }
    if changed {
        ctx.store.save(&st)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, status: Status, commits: usize, children: Vec<Node>) -> Node {
        Node {
            name: name.into(),
            parent: "main".into(),
            base: "0".into(),
            mr: None,
            status,
            commits,
            current: false,
            remote: None,
            children,
        }
    }

    fn mr(iid: u32, state: &str, target: &str) -> Mr {
        serde_json::from_value(json!({
            "iid": iid, "state": state, "target_branch": target,
            "draft": true, "detailed_merge_status": "mergeable",
            "head_pipeline": { "status": "running" }, "web_url": "https://x"
        }))
        .unwrap()
    }

    #[test]
    fn status_labels_and_serialization() {
        assert_eq!(Status::Ok.label(), "ok");
        assert_eq!(Status::NeedsRestack.label(), "needs-restack");
        assert_eq!(Status::Missing.label(), "missing");
        assert_eq!(
            serde_json::to_value(Status::NeedsRestack).unwrap(),
            "needs-restack"
        );
    }

    #[test]
    fn render_singular_plural_and_status() {
        let tree = vec![
            node(
                "a",
                Status::Ok,
                1,
                vec![node("b", Status::NeedsRestack, 2, vec![])],
            ),
            node("gone", Status::Missing, 0, vec![]),
        ];
        let mut out = String::new();
        render(&tree, "", &mut out);
        assert_eq!(
            out,
            "├─ a  1 commit\n│  └─ b  2 commits  needs-restack\n└─ gone  missing\n"
        );
    }

    #[test]
    fn render_marks_current_and_mr_number() {
        let mut n = node("a", Status::Ok, 0, vec![]);
        n.current = true;
        n.mr = Some(12);
        let mut out = String::new();
        render(&[n], "", &mut out);
        assert_eq!(out, "└─ a  !12  0 commits   ← current\n");
    }

    #[test]
    fn attach_sets_remote_info_and_mismatch() {
        let mut tree = vec![node(
            "a",
            Status::Ok,
            1,
            vec![node("b", Status::Ok, 1, vec![])],
        )];
        tree[0].children[0].parent = "a".into();
        let mut mrs = HashMap::new();
        mrs.insert("a".to_string(), mr(1, "opened", "main"));
        mrs.insert("b".to_string(), mr(2, "opened", "main")); // should target `a`
        attach(&mut tree, &mrs);
        let ra = tree[0].remote.as_ref().unwrap();
        assert!(!ra.target_mismatch && ra.draft);
        assert_eq!(ra.pipeline.as_deref(), Some("running"));
        assert_eq!(ra.merge_status.as_deref(), Some("mergeable"));
        let rb = tree[0].children[0].remote.as_ref().unwrap();
        assert!(rb.target_mismatch);
        assert_eq!(tree[0].children[0].mr, Some(2));

        let mut out = String::new();
        render(&tree, "", &mut out);
        assert!(
            out.contains("[opened, draft, mergeable, pipeline running]"),
            "{out}"
        );
        assert!(out.contains("target-mismatch (targets main)"), "{out}");
    }

    #[test]
    fn merged_mr_is_never_a_mismatch() {
        let mut tree = vec![node("a", Status::Ok, 1, vec![])];
        let mut mrs = HashMap::new();
        mrs.insert("a".to_string(), mr(1, "merged", "other"));
        attach(&mut tree, &mrs);
        assert!(!tree[0].remote.as_ref().unwrap().target_mismatch);
    }

    #[test]
    fn names_skips_missing_branches() {
        let tree = vec![node(
            "a",
            Status::Ok,
            1,
            vec![node(
                "m",
                Status::Missing,
                0,
                vec![node("c", Status::Ok, 1, vec![])],
            )],
        )];
        let mut out = vec![];
        names(&tree, &mut out);
        assert_eq!(out, ["a", "c"]);
    }
}
