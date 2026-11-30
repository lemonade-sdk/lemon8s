//! lemon8s's tag rules: who may use a session, and which engines may serve it. A label is a set
//! of tags, and the empty label is public data.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented,
        clippy::dbg_macro,
        clippy::indexing_slicing
    )
)]

mod denial;
mod label;

pub use denial::Denial;
pub use label::{Compartment, Label};

/// Someone cleared for `clearance` may use a session at `label` only if it's within that.
pub fn within_clearance(label: &Label, clearance: &Label) -> Result<(), Denial> {
    if label.is_subset(clearance) {
        Ok(())
    } else {
        Err(Denial::LabelExceedsClearance {
            requested: label.clone(),
            clearance: clearance.clone(),
        })
    }
}

/// An engine trusted for `trust` may serve a session at `label` only if it's within that.
pub fn trusted(label: &Label, trust: &Label) -> Result<(), Denial> {
    if label.is_subset(trust) {
        Ok(())
    } else {
        Err(Denial::DeploymentNotTrusted {
            session: label.clone(),
            trusted_for: trust.clone(),
        })
    }
}
