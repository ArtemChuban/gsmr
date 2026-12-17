use crate::state::State;

/// Direct children of `name`, sorted by name.
pub fn children(st: &State, name: &str) -> Vec<String> {
    st.branches
        .iter()
        .filter(|(_, b)| b.parent == name)
        .map(|(n, _)| n.clone())
        .collect()
}

/// Parent chain of `name` up to (excluding) the trunk, nearest first.
pub fn ancestors(st: &State, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = name;
    while let Some(b) = st.branches.get(cur) {
        // the length guard protects against a hand-edited state with a cycle
        if out.len() > st.branches.len() {
            break;
        }
        out.push(b.parent.clone());
        cur = &b.parent;
    }
    out.retain(|n| n != &st.trunk);
    out
}

/// True if `node` lies strictly below `ancestor`.
pub fn is_descendant(st: &State, ancestor: &str, node: &str) -> bool {
    ancestors(st, node).iter().any(|a| a == ancestor)
}

/// The top-level branch (child of the trunk) of the tree containing `name`.
pub fn root_of(st: &State, name: &str) -> Option<String> {
    if !st.branches.contains_key(name) {
        return None;
    }
    Some(
        ancestors(st, name)
            .pop()
            .unwrap_or_else(|| name.to_string()),
    )
}
