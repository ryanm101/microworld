//! MQTT topic string construction, per the source spec's `genesis/{world_id}/...`
//! convention (§33.3). Pure string formatting — no broker connection here.

/// `genesis/{world_id}/world/status`
pub fn world_status_topic(world_id: u64) -> String {
    format!("genesis/{world_id}/world/status")
}

/// `genesis/{world_id}/world/clock`
pub fn world_clock_topic(world_id: u64) -> String {
    format!("genesis/{world_id}/world/clock")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_status_topic_matches_the_source_spec_convention() {
        assert_eq!(world_status_topic(42), "genesis/42/world/status");
    }

    #[test]
    fn world_clock_topic_matches_the_source_spec_convention() {
        assert_eq!(world_clock_topic(42), "genesis/42/world/clock");
    }

    #[test]
    fn different_world_ids_produce_different_topics() {
        assert_ne!(world_status_topic(1), world_status_topic(2));
    }
}
