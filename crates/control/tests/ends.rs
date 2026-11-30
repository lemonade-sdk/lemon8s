//! A request ends once, by a cut, a completion, or a failure, and only that end is audited. The
//! only test in this binary that logs, as in `audit.rs`.

mod common;

use common::{Captured, DEPLOYMENT, NODE, World, denial, deployment, key_hash, name, remove};
use policy::Denial;

#[tokio::test]
async fn a_request_ends_once_and_only_its_end_is_audited() {
    let mut world = World::new();
    let (captured, _guard) = Captured::install();
    let cut = world
        .control
        .open_request(&key_hash("key-a"), None)
        .unwrap()
        .request;
    world
        .control
        .dispatch(&key_hash("key-a"), cut, &name(DEPLOYMENT))
        .unwrap();
    remove(
        &mut world.deployments,
        deployment(DEPLOYMENT, NODE, &["finance"]),
    );
    assert_eq!(world.control.recheck().len(), 1);
    let after_cut = captured.audit().len();

    for ended in [
        world.control.complete_request(&key_hash("key-a"), cut),
        world.control.fail_request(&key_hash("key-a"), cut),
    ] {
        assert_eq!(denial(ended), Denial::UnknownRequest);
    }
    let unstarted = world
        .control
        .open_request(&key_hash("key-a"), None)
        .unwrap()
        .request;
    assert_eq!(
        denial(
            world
                .control
                .complete_request(&key_hash("key-a"), unstarted)
        ),
        Denial::RequestNotStarted
    );

    let actions: Vec<String> = captured.audit()[after_cut..]
        .iter()
        .map(|line| line["lemon8s.action"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        actions,
        ["request_opened"],
        "nothing that didn't happen is audited"
    );
}
