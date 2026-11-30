//! The two tag rules: a session within its person's clearance, and within its engine's trust.

use policy::{Denial, Label};

#[test]
fn a_session_is_usable_only_within_its_persons_clearance() {
    let clearance = Label::new(["finance", "legal"]);

    for usable in [Label::public(), Label::new(["finance"]), clearance.clone()] {
        assert_eq!(policy::within_clearance(&usable, &clearance), Ok(()));
    }
    assert_eq!(
        policy::within_clearance(&Label::new(["finance", "hr"]), &clearance),
        Err(Denial::LabelExceedsClearance {
            requested: Label::new(["finance", "hr"]),
            clearance,
        })
    );
}

#[test]
fn an_engine_serves_a_session_only_within_its_trust() {
    let trust = Label::new(["finance", "legal"]).meet(&Label::new(["finance"]));

    assert_eq!(trust, Label::new(["finance"]));
    assert_eq!(policy::trusted(&Label::new(["finance"]), &trust), Ok(()));
    assert_eq!(
        policy::trusted(&Label::new(["legal"]), &trust),
        Err(Denial::DeploymentNotTrusted {
            session: Label::new(["legal"]),
            trusted_for: trust,
        })
    );
    assert_eq!(
        Label::new(["legal", "finance"]).to_string(),
        "finance,legal"
    );
}
