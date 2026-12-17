use serde::Serialize;
use serde_json::json;

use super::Ctx;
use crate::error::Result;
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
struct Node {
    name: String,
    parent: String,
    base: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    mr: Option<u32>,
    status: Status,
    commits: usize,
    current: bool,
    children: Vec<Node>,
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

pub fn run(ctx: &Ctx, all: bool) -> Result<Out> {
    let st = ctx.load()?;
    let current = ctx.git.current_branch()?;
    let roots = match current.as_deref().and_then(|c| graph::root_of(&st, c)) {
        Some(root) if !all => vec![root],
        _ => graph::children(&st, &st.trunk),
    };
    let tree = roots
        .iter()
        .map(|r| build(ctx, &st, r, current.as_deref()))
        .collect::<Result<Vec<_>>>()?;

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
