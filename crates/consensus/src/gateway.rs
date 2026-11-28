use std::collections::BTreeMap;

type NodeId = u64;

/// Gateway selection is logically separate from Raft leadership (per
/// SPEC-infrastructure.md §9.5): the Raft leader is *preferred* as
/// gateway, but gateway capability/failure must never itself trigger a
/// Raft election, and a non-leader may serve as gateway if the leader
/// can't provide external connectivity.
#[derive(Debug, Default, Clone)]
pub struct GatewayCapabilities {
    capable: BTreeMap<NodeId, bool>,
}

impl GatewayCapabilities {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn advertise(&mut self, node_id: NodeId, capable: bool) {
        self.capable.insert(node_id, capable);
    }

    fn is_capable(&self, node_id: NodeId) -> bool {
        self.capable.get(&node_id).copied().unwrap_or(false)
    }

    /// Selects the gateway: the current Raft leader if it has advertised
    /// gateway capability, otherwise the lowest-id node that has — a
    /// simple, deterministic tie-break so every node reaches the same
    /// answer independently from the same inputs. Returns `None` if no
    /// node has advertised capability at all (the world keeps running
    /// without a gateway; telemetry/external access is simply
    /// unavailable until one is capable again).
    pub fn select_gateway(&self, current_leader: Option<NodeId>) -> Option<NodeId> {
        if let Some(leader) = current_leader {
            if self.is_capable(leader) {
                return Some(leader);
            }
        }
        self.capable
            .iter()
            .filter(|(_, capable)| **capable)
            .map(|(id, _)| *id)
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_leader_is_preferred_as_gateway_when_capable() {
        let mut caps = GatewayCapabilities::new();
        caps.advertise(1, true);
        caps.advertise(2, true);
        assert_eq!(caps.select_gateway(Some(1)), Some(1));
    }

    #[test]
    fn a_gateway_incapable_leader_falls_back_to_another_eligible_node() {
        let mut caps = GatewayCapabilities::new();
        caps.advertise(1, false); // leader, but cannot provide external connectivity
        caps.advertise(2, true);
        caps.advertise(3, true);
        assert_eq!(
            caps.select_gateway(Some(1)),
            Some(2),
            "must fall back to an eligible non-leader node, not stay stuck on an incapable leader"
        );
    }

    #[test]
    fn a_gateway_incapable_node_is_never_selected_even_as_the_only_candidate() {
        let mut caps = GatewayCapabilities::new();
        caps.advertise(1, false);
        caps.advertise(2, false);
        assert_eq!(
            caps.select_gateway(Some(1)),
            None,
            "with no capable node at all, selection must return None rather than picking an incapable one"
        );
    }

    #[test]
    fn no_known_leader_still_selects_from_capable_nodes() {
        let mut caps = GatewayCapabilities::new();
        caps.advertise(2, true);
        caps.advertise(3, true);
        assert_eq!(caps.select_gateway(None), Some(2));
    }

    #[test]
    fn selection_is_deterministic_across_repeated_calls_with_the_same_inputs() {
        let mut caps = GatewayCapabilities::new();
        caps.advertise(5, true);
        caps.advertise(3, true);
        caps.advertise(9, true);
        let first = caps.select_gateway(None);
        let second = caps.select_gateway(None);
        assert_eq!(first, second);
        assert_eq!(first, Some(3));
    }
}
