//! `gsmr untrack`.

use crate::fixtures::chain;

#[test]
fn untrack_refuses_with_children_then_works_bottom_up() {
    let r = chain();
    assert_eq!(r.gsmr_err(&["untrack", "feat-a"]), "has_children");
    r.gsmr_ok(&["untrack", "feat-b"]);
    r.gsmr_ok(&["untrack", "feat-a"]);
    assert_eq!(r.gsmr_err(&["untrack", "feat-a"]), "not_tracked");
    // git branches are untouched
    r.git(&["rev-parse", "--verify", "feat-a"]);
    assert_eq!(r.gsmr_ok(&["ls"])["tree"].as_array().unwrap().len(), 0);
}
