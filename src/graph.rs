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

/// Descendants of `name` in depth-first order (parents before children), without `name`.
pub fn descendants(st: &State, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    // `seen` protects against a hand-edited state with a cycle
    let mut seen = std::collections::HashSet::from([name.to_string()]);
    collect_descendants(st, name, &mut seen, &mut out);
    out
}

fn collect_descendants(
    st: &State,
    name: &str,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<String>,
) {
    for c in children(st, name) {
        if seen.insert(c.clone()) {
            out.push(c.clone());
            collect_descendants(st, &c, seen, out);
        }
    }
}

/// The stack of `name`: its ancestors (top first), itself, all descendants.
pub fn stack_of(st: &State, name: &str) -> Vec<String> {
    let mut out: Vec<String> = ancestors(st, name).into_iter().rev().collect();
    out.push(name.to_string());
    out.extend(descendants(st, name));
    out
}

/// Every tracked branch reachable from the trunk, parents before children.
pub fn all_ordered(st: &State) -> Vec<String> {
    descendants(st, &st.trunk)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Branch;
    use std::collections::BTreeMap;

    /// `(name, parent)` pairs -> state with trunk `main`.
    fn st(edges: &[(&str, &str)]) -> State {
        let branches: BTreeMap<_, _> = edges
            .iter()
            .map(|(n, p)| {
                (
                    n.to_string(),
                    Branch {
                        parent: p.to_string(),
                        base: "0".into(),
                        mr: None,
                    },
                )
            })
            .collect();
        State {
            version: 1,
            trunk: "main".into(),
            remote: "origin".into(),
            branches,
        }
    }

    /// main -> a -> b -> c, a -> d, main -> x
    fn tree() -> State {
        st(&[
            ("a", "main"),
            ("b", "a"),
            ("c", "b"),
            ("d", "a"),
            ("x", "main"),
        ])
    }

    #[test]
    fn children_are_sorted_and_direct() {
        let s = tree();
        assert_eq!(children(&s, "a"), ["b", "d"]);
        assert_eq!(children(&s, "main"), ["a", "x"]);
        assert!(children(&s, "c").is_empty());
        assert!(children(&s, "unknown").is_empty());
    }

    #[test]
    fn ancestors_nearest_first_without_trunk() {
        let s = tree();
        assert_eq!(ancestors(&s, "c"), ["b", "a"]);
        assert_eq!(ancestors(&s, "a"), Vec::<String>::new());
        assert!(ancestors(&s, "unknown").is_empty());
    }

    #[test]
    fn ancestors_survive_a_cycle_in_hand_edited_state() {
        let s = st(&[("a", "b"), ("b", "a")]);
        // must terminate
        let _ = ancestors(&s, "a");
        let _ = stack_of(&s, "a").len();
    }

    #[test]
    fn is_descendant_is_strict() {
        let s = tree();
        assert!(is_descendant(&s, "a", "c"));
        assert!(is_descendant(&s, "b", "c"));
        assert!(!is_descendant(&s, "c", "c"));
        assert!(!is_descendant(&s, "d", "c"));
        assert!(!is_descendant(&s, "c", "a"));
        assert!(!is_descendant(&s, "x", "a"));
    }

    #[test]
    fn root_of_returns_top_level_branch() {
        let s = tree();
        assert_eq!(root_of(&s, "c").as_deref(), Some("a"));
        assert_eq!(root_of(&s, "a").as_deref(), Some("a"));
        assert_eq!(root_of(&s, "x").as_deref(), Some("x"));
        assert_eq!(root_of(&s, "main"), None);
        assert_eq!(root_of(&s, "nope"), None);
    }

    #[test]
    fn descendants_depth_first_parents_before_children() {
        let s = tree();
        assert_eq!(descendants(&s, "a"), ["b", "c", "d"]);
        assert_eq!(descendants(&s, "main"), ["a", "b", "c", "d", "x"]);
        assert!(descendants(&s, "c").is_empty());
    }

    #[test]
    fn stack_of_is_ancestors_self_descendants() {
        let s = tree();
        assert_eq!(stack_of(&s, "b"), ["a", "b", "c"]);
        assert_eq!(stack_of(&s, "a"), ["a", "b", "c", "d"]);
        assert_eq!(stack_of(&s, "x"), ["x"]);
    }

    #[test]
    fn all_ordered_parents_first() {
        let s = tree();
        let all = all_ordered(&s);
        assert_eq!(all.len(), 5);
        for (n, b) in &s.branches {
            if b.parent != "main" {
                let pi = all.iter().position(|x| *x == b.parent).unwrap();
                let ni = all.iter().position(|x| x == n).unwrap();
                assert!(pi < ni, "{} must come before {n}", b.parent);
            }
        }
    }

    #[test]
    fn empty_state() {
        let s = st(&[]);
        assert!(all_ordered(&s).is_empty());
        assert!(children(&s, "main").is_empty());
    }
}
