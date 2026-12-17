use serde_json::json;

use super::Ctx;
use crate::error::{Error, Result};
use crate::graph;
use crate::output::Out;

pub fn run(ctx: &Ctx, branch: String) -> Result<Out> {
    ctx.require_idle_and_clean()?;
    let _lock = ctx.store.lock()?;
    let mut st = ctx.load()?;

    if !st.branches.contains_key(&branch) {
        return Err(Error::NotTracked(branch));
    }
    let children = graph::children(&st, &branch);
    if !children.is_empty() {
        return Err(Error::HasChildren { branch, children });
    }
    st.branches.remove(&branch);
    ctx.store.save(&st)?;
    Ok(Out::new(
        json!({ "branch": branch }),
        format!("untracked `{branch}`"),
    ))
}
