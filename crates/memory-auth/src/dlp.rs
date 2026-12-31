//! Information-Flow Classification DLP powered by [`opensecond_route::lattice::may_flow`].
//!
//! Maps [`ClassificationTier`] onto Denning/DIFC [`Secrecy`] labels so restricted or confidential
//! enterprise memories cannot leak into lower-clearance Spaces, public embed channels, or
//! unapproved cloud LLM egress destinations.

use opensecond_memory_sdk::ClassificationTier;
use opensecond_route::lattice::may_flow;
use opensecond_route::{Integrity, Secrecy, SinkClearance, TrustLabel};

/// Converts a [`ClassificationTier`] to its corresponding [`opensecond_route::Secrecy`] level.
#[must_use]
pub const fn to_secrecy(tier: ClassificationTier) -> Secrecy {
    match tier {
        ClassificationTier::Public => Secrecy::Public,
        ClassificationTier::Internal => Secrecy::Internal,
        ClassificationTier::Confidential => Secrecy::Confidential,
        ClassificationTier::Restricted => Secrecy::PersonalPrivate,
    }
}

/// Result of a DIFC classification flow check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DlpFlowCheck {
    /// Whether the flow is permitted by the Denning `TrustLattice`.
    pub allowed: bool,
    /// Human-readable denial reason when blocked.
    pub reason: Option<String>,
}

/// Evaluates whether data classified at `source_tier` inside audience `source_audience` may flow
/// to a sink with `sink_clearance` and `cloud_egress` using [`may_flow`].
#[must_use]
pub fn check_classification_flow(
    source_tier: ClassificationTier,
    source_audience: &str,
    sink_clearance: ClassificationTier,
    sink_audience: &str,
    cloud_egress: bool,
) -> DlpFlowCheck {
    let allow_cloud = !matches!(source_tier, ClassificationTier::Restricted);
    let label = TrustLabel::new(
        to_secrecy(source_tier),
        Integrity::OwnerTrusted,
        [source_audience],
        allow_cloud,
    );
    let sink = SinkClearance::new(to_secrecy(sink_clearance), cloud_egress, sink_audience);
    match may_flow(&label, &sink) {
        Ok(()) => DlpFlowCheck {
            allowed: true,
            reason: None,
        },
        Err(reason) => DlpFlowCheck {
            allowed: false,
            reason: Some(format!("{reason:?}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_lattice_blocks_downgrades_cross_audience_and_restricted_cloud_egress() {
        assert!(
            check_classification_flow(
                ClassificationTier::Internal,
                "ws:acme",
                ClassificationTier::Internal,
                "ws:acme",
                false
            )
            .allowed
        );
        assert!(
            !check_classification_flow(
                ClassificationTier::Confidential,
                "ws:acme",
                ClassificationTier::Public,
                "ws:acme",
                false
            )
            .allowed
        );
        assert!(
            !check_classification_flow(
                ClassificationTier::Restricted,
                "ws:acme",
                ClassificationTier::Restricted,
                "ws:acme",
                true
            )
            .allowed
        );
        assert!(
            check_classification_flow(
                ClassificationTier::Restricted,
                "ws:acme",
                ClassificationTier::Restricted,
                "ws:acme",
                false
            )
            .allowed
        );
        assert!(
            !check_classification_flow(
                ClassificationTier::Internal,
                "ws:acme",
                ClassificationTier::Internal,
                "ws:other",
                false
            )
            .allowed
        );
    }
}
