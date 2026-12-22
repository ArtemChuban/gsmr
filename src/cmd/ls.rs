use std::collections::HashMap;
use std::io::IsTerminal;

use serde::Serialize;
use serde_json::json;

use super::Ctx;
use crate::cli::ColorMode;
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
    #[serde(skip)]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote: Option<Remote>,
    children: Vec<Node>,
}

/// Merge requests of the given branches. With a known project they come from one
/// GraphQL request; whatever it does not answer (or everything, if it fails) is
/// looked up branch by branch.
fn fetch_remote(
    ctx: &Ctx,
    st: &State,
    names: &[String],
    project: Option<&str>,
) -> Result<HashMap<String, Mr>> {
    let Some(path) = project.and_then(project_path) else {
        return fetch_each(ctx, st, names);
    };
    let iids: Vec<u32> = names.iter().filter_map(|n| st.branches[n].mr).collect();
    let uncached: Vec<String> = names
        .iter()
        .filter(|n| st.branches[*n].mr.is_none())
        .cloned()
        .collect();
    let Ok(batch) = ctx.glab.mrs_batch(path, &iids, &uncached) else {
        return fetch_each(ctx, st, names);
    };
    let mut found = HashMap::new();
    let mut rest = Vec::new();
    for name in names {
        let mr = match st.branches[name].mr {
            Some(iid) => batch.by_iid.iter().find(|m| m.iid == iid),
            None => batch.by_branch.iter().find(|m| &m.source_branch == name),
        };
        match (mr, st.branches[name].mr) {
            (Some(mr), _) => {
                found.insert(name.clone(), mr.clone());
            }
            // a cached MR the batch did not return: let the single lookup decide
            (None, Some(_)) => rest.push(name.clone()),
            (None, None) => {}
        }
    }
    if !rest.is_empty() {
        found.extend(fetch_each(ctx, st, &rest)?);
    }
    Ok(found)
}

/// Merge requests of the given branches, looked up in parallel. A cached IID is
/// viewed directly; otherwise the open MR of the source branch is searched.
fn fetch_each(ctx: &Ctx, st: &State, names: &[String]) -> Result<HashMap<String, Mr>> {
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
            if mr.web_url.is_some() {
                n.url = mr.web_url.clone();
            }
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

/// MRs found by the remote lookup have no URL yet when `web_url` was absent.
fn fill_urls(nodes: &mut [Node], project: Option<&str>) {
    for n in nodes {
        if n.url.is_none()
            && let (Some(iid), Some(p)) = (n.mr, project)
        {
            n.url = Some(mr_url(p, iid));
        }
        fill_urls(&mut n.children, project);
    }
}

fn names(nodes: &[Node], out: &mut Vec<String>) {
    for n in nodes {
        out.push(n.name.clone());
        names(&n.children, out);
    }
}

fn build(
    ctx: &Ctx,
    st: &State,
    name: &str,
    current: Option<&str>,
    project: Option<&str>,
) -> Result<Node> {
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
        .map(|c| build(ctx, st, c, current, project))
        .collect::<Result<_>>()?;
    Ok(Node {
        name: name.to_string(),
        parent: b.parent.clone(),
        base: b.base.clone(),
        mr: b.mr,
        status,
        commits,
        current: current == Some(name),
        url: b.mr.zip(project).map(|(iid, p)| mr_url(p, iid)),
        remote: None,
        children,
    })
}

/// ANSI styling; every method is the identity when disabled.
struct Style {
    on: bool,
}

impl Style {
    fn auto(mode: ColorMode) -> Style {
        let on = match mode {
            ColorMode::Always => true,
            ColorMode::Never => false,
            ColorMode::Auto => {
                std::io::stdout().is_terminal()
                    && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
                    && std::env::var("TERM").is_ok_and(|t| t != "dumb")
            }
        };
        Style { on }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.on {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    /// OSC 8 terminal hyperlink; plain text when disabled or without a URL.
    fn link(&self, url: Option<&str>, text: &str) -> String {
        match url {
            Some(url) if self.on => format!("\x1b]8;;{url}\x1b\\{text}\x1b]8;;\x1b\\"),
            _ => text.to_string(),
        }
    }
}

struct Row {
    tree: String,
    name: String,
    current: bool,
    mr: Option<(u32, Option<String>)>,
    commits: String,
    /// One-cell columns, kept apart so they stay aligned across rows.
    restack: Option<String>,
    pipeline: Option<String>,
    flags: Vec<String>,
}

fn pipeline_flag(st: &Style, status: &str) -> Option<String> {
    Some(match status {
        "success" => st.paint("32", "✓"),
        "failed" => st.paint("31", "✗"),
        "running" | "pending" | "created" | "preparing" | "waiting_for_resource" | "scheduled" => {
            st.paint("33", "●")
        }
        "canceled" | "canceling" | "skipped" | "manual" => st.paint("2", "○"),
        _ => return None,
    })
}

fn remote_flags(st: &Style, n: &Node, r: &Remote, flags: &mut Vec<String>) {
    match r.state.as_str() {
        "opened" => {}
        "merged" => flags.push(st.paint("35", "merged")),
        "closed" => flags.push(st.paint("31", "closed")),
        other => flags.push(other.to_string()),
    }
    if r.draft {
        flags.push(st.paint("2", "draft"));
    }
    match r.merge_status.as_deref() {
        Some("not_approved") => flags.push(st.paint("33", "approval")),
        Some("conflict") => flags.push(st.paint("31", "conflicts")),
        Some("need_rebase") => flags.push(st.paint("33", "rebase")),
        Some("discussions_not_resolved") => flags.push(st.paint("33", "discussions")),
        Some("blocked_status") => flags.push(st.paint("33", "blocked")),
        _ => {}
    }
    if r.target_mismatch {
        flags.push(st.paint(
            "31",
            &format!("⚠ targets {} (expected {})", r.target_branch, n.parent),
        ));
    }
}

fn rows(nodes: &[Node], prefix: &str, st: &Style, out: &mut Vec<Row>) {
    for (i, n) in nodes.iter().enumerate() {
        let last = i + 1 == nodes.len();
        let mut flags = Vec::new();
        match n.status {
            Status::Ok | Status::NeedsRestack => {}
            Status::Missing => flags.push(st.paint("31", "missing")),
        }
        if let Some(r) = &n.remote {
            remote_flags(st, n, r, &mut flags);
        }
        if n.current {
            flags.push(st.paint("2", "← current"));
        }
        let pipeline = n
            .remote
            .as_ref()
            .and_then(|r| r.pipeline.as_deref())
            .and_then(|p| pipeline_flag(st, p));
        out.push(Row {
            tree: format!("{prefix}{}", if last { "└─ " } else { "├─ " }),
            name: n.name.clone(),
            current: n.current,
            mr: n.mr.map(|m| (m, n.url.clone())),
            commits: if n.status == Status::Missing {
                String::new()
            } else {
                format!("+{}", n.commits)
            },
            restack: (n.status == Status::NeedsRestack).then(|| st.paint("33", "↻")),
            pipeline,
            flags,
        });
        rows(
            &n.children,
            &format!("{prefix}{}", if last { "   " } else { "│  " }),
            st,
            out,
        );
    }
}

fn render(nodes: &[Node], st: &Style, out: &mut String) {
    let mut list = Vec::new();
    rows(nodes, "", st, &mut list);
    let width = |s: &str| s.chars().count();
    let left_w = list
        .iter()
        .map(|r| width(&r.tree) + width(&r.name))
        .max()
        .unwrap_or(0);
    let mr_w = list
        .iter()
        .filter_map(|r| r.mr.as_ref().map(|(m, _)| width(&format!("!{m}"))))
        .max()
        .unwrap_or(0);
    let commits_w = list.iter().map(|r| width(&r.commits)).max().unwrap_or(0);
    let has_restack = list.iter().any(|r| r.restack.is_some());
    let has_pipeline = list.iter().any(|r| r.pipeline.is_some());
    for r in &list {
        let name_style = if r.current { "1;32" } else { "1" };
        let mut line = st.paint("2", &r.tree);
        line.push_str(&st.paint(name_style, &r.name));
        line.push_str(&" ".repeat(left_w - width(&r.tree) - width(&r.name)));
        if mr_w > 0 {
            line.push_str("  ");
            let plain =
                r.mr.as_ref()
                    .map(|(m, _)| format!("!{m}"))
                    .unwrap_or_default();
            if let Some((_, url)) = &r.mr {
                line.push_str(&st.link(url.as_deref(), &st.paint("36", &plain)));
            }
            line.push_str(&" ".repeat(mr_w - width(&plain)));
        }
        line.push_str("  ");
        line.push_str(&" ".repeat(commits_w - width(&r.commits)));
        line.push_str(&st.paint("2", &r.commits));
        for (on, cell) in [(has_restack, &r.restack), (has_pipeline, &r.pipeline)] {
            if on {
                line.push_str("  ");
                line.push_str(cell.as_deref().unwrap_or(" "));
            }
        }
        for f in &r.flags {
            line.push_str("  ");
            line.push_str(f);
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
}

/// `https://host/group/project` of an `origin` URL (ssh or http), if recognizable.
fn project_url(origin: &str) -> Option<String> {
    let o = origin.trim().trim_end_matches('/');
    let o = o.strip_suffix(".git").unwrap_or(o);
    let (host, path) = if let Some(rest) = o
        .strip_prefix("https://")
        .or_else(|| o.strip_prefix("http://"))
        .or_else(|| o.strip_prefix("ssh://"))
    {
        let rest = rest.split_once('@').map_or(rest, |(_, r)| r);
        let (host, path) = rest.split_once('/')?;
        let host = if o.starts_with("ssh://") {
            host.split(':').next()?
        } else {
            host
        };
        (host, path)
    } else {
        let rest = o.split_once('@').map_or(o, |(_, r)| r);
        rest.split_once(':')?
    };
    if host.is_empty() || path.is_empty() {
        return None;
    }
    Some(format!("https://{host}/{}", path.trim_start_matches('/')))
}

/// `group/project` of a `https://host/group/project` URL.
fn project_path(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    rest.split_once('/')
        .map(|(_, p)| p)
        .filter(|p| !p.is_empty())
}

fn mr_url(project: &str, iid: u32) -> String {
    format!("{project}/-/merge_requests/{iid}")
}

pub fn run(ctx: &Ctx, all: bool, remote: bool, color: ColorMode) -> Result<Out> {
    let st = ctx.load()?;
    let current = ctx.git.current_branch()?;
    let roots = match current.as_deref().and_then(|c| graph::root_of(&st, c)) {
        Some(root) if !all => vec![root],
        _ => graph::children(&st, &st.trunk),
    };
    let project = ctx.git.origin_url()?.and_then(|u| project_url(&u));
    let mut tree = roots
        .iter()
        .map(|r| build(ctx, &st, r, current.as_deref(), project.as_deref()))
        .collect::<Result<Vec<_>>>()?;

    if remote {
        let mut listed = Vec::new();
        names(&tree, &mut listed);
        let mrs = fetch_remote(ctx, &st, &listed, project.as_deref())?;
        attach(&mut tree, &mrs);
        fill_urls(&mut tree, project.as_deref());
        cache_mrs(ctx, &st, &mrs)?;
    }

    let mut text = format!("{}\n", st.trunk);
    render(&tree, &Style::auto(color), &mut text);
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

/// Remembers the MR numbers found by a remote lookup. `ls` only reads, so this
/// is best-effort: while another process holds the lock the cache is skipped.
fn cache_mrs(ctx: &Ctx, seen: &State, mrs: &HashMap<String, Mr>) -> Result<()> {
    let is_new = |(name, mr): (&String, &Mr)| {
        seen.branches
            .get(name)
            .is_some_and(|b| b.mr != Some(mr.iid))
    };
    if !mrs.iter().any(is_new) {
        return Ok(());
    }
    let Ok(_lock) = ctx.store.lock() else {
        return Ok(());
    };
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
            url: None,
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
    fn status_serialization() {
        assert_eq!(
            serde_json::to_value(Status::NeedsRestack).unwrap(),
            "needs-restack"
        );
    }

    const PLAIN: Style = Style { on: false };

    fn rendered(tree: &[Node], st: &Style) -> String {
        let mut out = String::new();
        render(tree, st, &mut out);
        out
    }

    #[test]
    fn render_aligns_columns_and_marks_status() {
        let tree = vec![
            node(
                "a",
                Status::Ok,
                1,
                vec![node("bb", Status::NeedsRestack, 12, vec![])],
            ),
            node("gone", Status::Missing, 0, vec![]),
        ];
        assert_eq!(
            rendered(&tree, &PLAIN),
            "├─ a       +1\n│  └─ bb  +12  ↻\n└─ gone           missing\n"
        );
    }

    #[test]
    fn render_marks_current_and_links_mr_number() {
        let mut n = node("a", Status::Ok, 0, vec![]);
        n.current = true;
        n.mr = Some(12);
        n.url = Some("https://h/p/-/merge_requests/12".into());
        assert_eq!(rendered(&[n], &PLAIN), "└─ a  !12  +0  ← current\n");
    }

    #[test]
    fn color_styles_name_and_hyperlinks_mr() {
        let mut n = node("a", Status::NeedsRestack, 3, vec![]);
        n.mr = Some(7);
        n.url = Some("https://h/p/-/merge_requests/7".into());
        let out = rendered(&[n], &Style { on: true });
        assert!(out.contains("\x1b[1ma\x1b[0m"), "{out:?}");
        assert!(
            out.contains(
                "\x1b]8;;https://h/p/-/merge_requests/7\x1b\\\x1b[36m!7\x1b[0m\x1b]8;;\x1b\\"
            ),
            "{out:?}"
        );
        assert!(out.contains("\x1b[33m↻\x1b[0m"), "{out:?}");
    }

    #[test]
    fn project_url_from_origin_forms() {
        for o in [
            "git@gitlab.com:grp/sub/proj.git",
            "https://gitlab.com/grp/sub/proj.git",
            "https://user:tok@gitlab.com/grp/sub/proj",
            "ssh://git@gitlab.com:2222/grp/sub/proj.git",
        ] {
            assert_eq!(
                project_url(o).as_deref(),
                Some("https://gitlab.com/grp/sub/proj"),
                "{o}"
            );
        }
        assert_eq!(project_url("/local/path"), None);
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

        let out = rendered(&tree, &PLAIN);
        assert!(out.contains("●  draft"), "{out}");
        assert!(
            !out.contains("opened") && !out.contains("mergeable"),
            "{out}"
        );
        assert!(out.contains("⚠ targets main (expected a)"), "{out}");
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
    fn names_includes_missing_branches() {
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
        assert_eq!(out, ["a", "m", "c"]);
    }
}
