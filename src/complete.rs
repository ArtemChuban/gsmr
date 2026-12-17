//! Dynamic shell completion of branch names (best effort: errors yield no candidates).

use std::ffi::OsStr;

use clap_complete::engine::{ArgValueCompleter, CompletionCandidate};

use crate::cmd::Ctx;
use crate::state::State;

/// Minimal query length for subsequence (fuzzy) matches, to keep short queries from matching everything.
const FUZZY_MIN_LEN: usize = 3;

fn is_separator(c: char) -> bool {
    matches!(c, '/' | '-' | '_' | '.')
}

/// Match quality, lower is better: 0 prefix, 1 prefix of a segment, 2 subsequence. Case-insensitive.
fn match_level(name: &str, query: &str) -> Option<u8> {
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let query: Vec<char> = query.to_lowercase().chars().collect();
    if query.is_empty() || name.starts_with(&query) {
        return Some(0);
    }
    let at_segment_start =
        (1..name.len()).any(|i| is_separator(name[i - 1]) && name[i..].starts_with(&query));
    if at_segment_start {
        return Some(1);
    }
    if query.len() >= FUZZY_MIN_LEN {
        let mut rest = name.iter();
        if query.iter().all(|q| rest.any(|c| c == q)) {
            return Some(2);
        }
    }
    None
}

/// Names matching `query`, best matches first (stable within one level).
fn rank(names: Vec<String>, query: &str) -> Vec<String> {
    let mut scored: Vec<(u8, String)> = names
        .into_iter()
        .filter_map(|n| match_level(&n, query).map(|l| (l, n)))
        .collect();
    scored.sort_by_key(|(level, _)| *level);
    scored.into_iter().map(|(_, n)| n).collect()
}

fn candidates(names: Vec<String>, current: &OsStr) -> Vec<CompletionCandidate> {
    rank(names, &current.to_string_lossy())
        .into_iter()
        .map(CompletionCandidate::new)
        .collect()
}

fn state(ctx: &Ctx) -> Option<State> {
    ctx.load().ok()
}

/// Local branches, trunk excluded: candidates for `track <branch>`.
fn git_branches(current: &OsStr) -> Vec<CompletionCandidate> {
    let Ok(ctx) = Ctx::open() else { return vec![] };
    let Ok(out) = ctx
        .git
        .run(&["for-each-ref", "--format=%(refname:short)", "refs/heads"])
    else {
        return vec![];
    };
    let trunk = state(&ctx).map(|s| s.trunk);
    let names = out
        .lines()
        .filter(|b| Some(*b) != trunk.as_deref())
        .map(String::from)
        .collect();
    candidates(names, current)
}

/// Tracked branches: candidates for `untrack <branch>`.
fn tracked_branches(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(st) = Ctx::open().ok().and_then(|c| state(&c)) else {
        return vec![];
    };
    candidates(st.branches.keys().cloned().collect(), current)
}

/// Trunk plus tracked branches: candidates for `--parent`.
fn parents(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(st) = Ctx::open().ok().and_then(|c| state(&c)) else {
        return vec![];
    };
    let mut names = vec![st.trunk.clone()];
    names.extend(st.branches.keys().cloned());
    candidates(names, current)
}

pub fn git_branch() -> ArgValueCompleter {
    ArgValueCompleter::new(git_branches)
}

pub fn tracked_branch() -> ArgValueCompleter {
    ArgValueCompleter::new(tracked_branches)
}

pub fn parent_branch() -> ArgValueCompleter {
    ArgValueCompleter::new(parents)
}

#[cfg(test)]
mod tests {
    use super::{is_separator, match_level, rank};

    fn names() -> Vec<String> {
        [
            "feat/CCT-3908-last-winnings-block",
            "feat/CCT-1-auth",
            "fix-x",
            "main-fix",
        ]
        .map(String::from)
        .to_vec()
    }

    #[test]
    fn empty_query_keeps_everything_in_order() {
        assert_eq!(rank(names(), ""), names());
    }

    #[test]
    fn matches_ticket_number_and_words_inside_name() {
        assert_eq!(rank(names(), "3908"), ["feat/CCT-3908-last-winnings-block"]);
        assert_eq!(rank(names(), "winn"), ["feat/CCT-3908-last-winnings-block"]);
        assert_eq!(
            rank(names(), "CCT-39"),
            ["feat/CCT-3908-last-winnings-block"]
        );
        assert_eq!(
            rank(names(), "feat/cct"),
            ["feat/CCT-3908-last-winnings-block", "feat/CCT-1-auth"]
        );
    }

    #[test]
    fn subsequence_needs_three_chars_and_ranks_last() {
        assert_eq!(
            rank(names(), "cct3908"),
            ["feat/CCT-3908-last-winnings-block"]
        );
        assert!(rank(names(), "ft").is_empty());
        // prefix first, then segment start, then subsequence
        let n = ["a-fix", "fix-x", "f-i-x-y"].map(String::from).to_vec();
        assert_eq!(rank(n, "fix"), ["fix-x", "a-fix", "f-i-x-y"]);
    }

    #[test]
    fn no_match_is_empty() {
        assert!(rank(names(), "zzz").is_empty());
    }

    #[test]
    fn is_case_insensitive() {
        assert_eq!(rank(names(), "FIX-X"), ["fix-x"]);
        assert_eq!(rank(names(), "MAIN"), ["main-fix"]);
    }

    #[test]
    fn short_query_matches_prefix_or_segment_only() {
        // "fx" would be a subsequence of "fix-x", but is too short for fuzzy matching
        assert!(rank(names(), "fx").is_empty());
        assert_eq!(rank(names(), "x"), ["fix-x"]);
        assert_eq!(rank(names(), "auth"), ["feat/CCT-1-auth"]);
    }

    #[test]
    fn order_is_stable_within_a_level() {
        let n = ["b-x", "a-x", "c-x"].map(String::from).to_vec();
        assert_eq!(rank(n, "x"), ["b-x", "a-x", "c-x"]);
    }

    #[test]
    fn unicode_names_do_not_panic() {
        let n = ["фича-один".to_string(), "ascii".to_string()];
        assert_eq!(rank(n.to_vec(), "один"), ["фича-один"]);
        assert!(rank(n.to_vec(), "ЯЯЯ").is_empty());
    }

    #[test]
    fn separators_are_recognised() {
        assert!(is_separator('/') && is_separator('-') && is_separator('_') && is_separator('.'));
        assert!(!is_separator('a') && !is_separator(' '));
        assert_eq!(match_level("a.b", "b"), Some(1));
        assert_eq!(match_level("a_b", "b"), Some(1));
        assert_eq!(match_level("ab", "b"), None);
    }
}
