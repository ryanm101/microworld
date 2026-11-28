use identifiers::{IncarnationId, NodeId, WorldId};
use protocol::{Envelope, MessageType};
use std::collections::HashMap;

/// Splits `payload` into one or more `Envelope`s, each carrying its slice
/// plus `fragment_index`/`fragment_count` so the receiver can reassemble
/// regardless of arrival order. An empty payload still produces exactly
/// one (empty) fragment, so "one envelope per logical message" holds
/// even for zero-byte messages.
#[allow(clippy::too_many_arguments)]
pub fn fragment_message(
    world_id: WorldId,
    source_node_id: NodeId,
    destination_node_id: NodeId,
    source_incarnation: IncarnationId,
    message_id: u64,
    message_type: MessageType,
    sequence_number: u64,
    simulation_tick: u64,
    payload: &[u8],
    max_fragment_size: usize,
) -> Vec<Envelope> {
    let max_fragment_size = max_fragment_size.max(1);
    let chunks: Vec<&[u8]> = if payload.is_empty() {
        vec![&[][..]]
    } else {
        payload.chunks(max_fragment_size).collect()
    };
    // `fragment_count` is a u16 in the wire envelope; a message needing
    // more than 65535 fragments is out of scope for this MVP.
    let fragment_count = u16::try_from(chunks.len())
        .expect("payload too large to fragment into a u16 fragment count");
    chunks
        .into_iter()
        .enumerate()
        .map(|(index, chunk)| {
            Envelope::new(
                world_id,
                source_node_id,
                destination_node_id,
                source_incarnation,
                message_id,
                message_type,
                sequence_number,
                simulation_tick,
                index as u16,
                fragment_count,
                chunk.to_vec(),
            )
        })
        .collect()
}

struct PendingReassembly {
    fragment_count: u16,
    fragments: HashMap<u16, Vec<u8>>,
}

/// Reassembles fragmented messages keyed by `(source_node_id, message_id)`.
/// Assumes the caller has already called `Envelope::verify()` on each
/// fragment — this only handles ordering/completeness, not integrity.
#[derive(Default)]
pub struct FragmentReassembler {
    pending: HashMap<(NodeId, u64), PendingReassembly>,
}

impl FragmentReassembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one received fragment. Returns the complete, correctly
    /// ordered payload once every fragment for its `(source, message_id)`
    /// has arrived; otherwise `None`. Malformed fragments (zero fragment
    /// count, an index that doesn't fit within their own claimed count,
    /// or a fragment_count that disagrees with the one already recorded
    /// for this message) are silently ignored rather than allowed to
    /// corrupt an in-progress or future reassembly.
    pub fn accept(&mut self, envelope: &Envelope) -> Option<Vec<u8>> {
        if envelope.fragment_count == 0 || envelope.fragment_index >= envelope.fragment_count {
            return None;
        }
        let key = (envelope.source_node_id, envelope.message_id);
        let state = self
            .pending
            .entry(key)
            .or_insert_with(|| PendingReassembly {
                fragment_count: envelope.fragment_count,
                fragments: HashMap::new(),
            });
        if state.fragment_count != envelope.fragment_count {
            return None;
        }
        state
            .fragments
            .insert(envelope.fragment_index, envelope.payload.clone());

        if state.fragments.len() == usize::from(state.fragment_count) {
            let complete = self.pending.remove(&key).expect("just inserted above");
            let mut payload = Vec::new();
            for index in 0..complete.fragment_count {
                payload.extend_from_slice(&complete.fragments[&index]);
            }
            Some(payload)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use identifiers::{IncarnationId, NodeId, WorldId};
    use protocol::{Envelope, MessageType};

    fn fragment_test_message(payload: &[u8], max_fragment_size: usize) -> Vec<Envelope> {
        fragment_message(
            WorldId::new(1),
            NodeId::new(1),
            NodeId::new(2),
            IncarnationId::new(1),
            100, // message_id
            MessageType::Application,
            0,
            0,
            payload,
            max_fragment_size,
        )
    }

    #[test]
    fn a_large_payload_splits_into_multiple_fragments_with_consistent_metadata() {
        let payload = vec![7u8; 25];
        let fragments = fragment_test_message(&payload, 10);
        assert_eq!(fragments.len(), 3); // 10 + 10 + 5
        for (i, fragment) in fragments.iter().enumerate() {
            assert_eq!(fragment.fragment_index, i as u16);
            assert_eq!(fragment.fragment_count, 3);
            assert!(fragment.verify().is_ok());
        }
    }

    #[test]
    fn fragments_reassemble_into_the_original_payload_in_order() {
        let payload = vec![1u8, 2, 3, 4, 5, 6, 7, 8, 9];
        let fragments = fragment_test_message(&payload, 4);

        let mut reassembler = FragmentReassembler::new();
        let mut result = None;
        for fragment in &fragments {
            result = reassembler.accept(fragment);
        }
        assert_eq!(result, Some(payload));
    }

    #[test]
    fn out_of_order_fragment_arrival_still_reassembles_correctly() {
        let payload = vec![10u8, 20, 30, 40, 50, 60, 70];
        let mut fragments = fragment_test_message(&payload, 2);
        fragments.reverse(); // worst case: fully reversed arrival order

        let mut reassembler = FragmentReassembler::new();
        let mut result = None;
        for fragment in &fragments {
            result = reassembler.accept(fragment);
        }
        assert_eq!(result, Some(payload));
    }

    #[test]
    fn an_incomplete_fragment_set_never_produces_a_partial_result() {
        let payload = vec![1u8; 20];
        let fragments = fragment_test_message(&payload, 5); // 4 fragments

        let mut reassembler = FragmentReassembler::new();
        for fragment in &fragments[..fragments.len() - 1] {
            let result = reassembler.accept(fragment);
            assert_eq!(
                result, None,
                "must not complete before every fragment arrives"
            );
        }
    }

    #[test]
    fn a_fragment_with_an_inconsistent_fragment_count_is_ignored_not_corrupting() {
        let payload = vec![1u8; 15];
        let fragments = fragment_test_message(&payload, 5); // fragment_count == 3
        assert_eq!(fragments[0].fragment_count, 3);

        let mut reassembler = FragmentReassembler::new();
        // Establish the real reassembly with fragment 0.
        assert_eq!(reassembler.accept(&fragments[0]), None);

        // A bogus fragment for the same message_id claiming a different
        // fragment_count must be ignored, not allowed to corrupt state.
        let mut bogus = fragments[1].clone();
        bogus.fragment_count = 99;
        assert_eq!(reassembler.accept(&bogus), None);

        // The real remaining fragments still complete the message correctly.
        assert_eq!(reassembler.accept(&fragments[1]), None);
        assert_eq!(reassembler.accept(&fragments[2]), Some(payload));
    }

    #[test]
    fn a_fragment_whose_index_exceeds_its_own_count_is_ignored() {
        let payload = vec![1u8; 10];
        let fragments = fragment_test_message(&payload, 5); // fragment_count == 2
        let mut malformed = fragments[0].clone();
        malformed.fragment_index = 50;
        malformed.fragment_count = 2;

        let mut reassembler = FragmentReassembler::new();
        assert_eq!(reassembler.accept(&malformed), None);
        // Reassembler must still be usable afterward for a genuine message.
        assert_eq!(reassembler.accept(&fragments[0]), None);
        assert_eq!(reassembler.accept(&fragments[1]), Some(payload));
    }

    #[test]
    fn a_large_payload_fragments_and_reassembles_over_the_simulated_transport() {
        use crate::simulated::{SimulatedNetwork, SimulatedNetworkConfig, SimulatedTransport};
        use platform_api::Transport;
        use std::sync::{Arc, Mutex};

        let config = SimulatedNetworkConfig {
            loss_probability: 0.0,
            duplication_probability: 0.0,
            latency_min_ticks: 0,
            latency_max_ticks: 0,
        };
        let network = Arc::new(Mutex::new(SimulatedNetwork::new(config, 1)));
        let mut sender = SimulatedTransport::new(NodeId::new(1), network.clone());
        let mut receiver = SimulatedTransport::new(NodeId::new(2), network.clone());

        let payload: Vec<u8> = (0..250u16).map(|n| (n % 256) as u8).collect();
        let fragments = fragment_test_message(&payload, 32); // larger than one "packet"
        assert!(
            fragments.len() > 1,
            "payload should actually need fragmenting"
        );

        for fragment in &fragments {
            let bytes = postcard::to_allocvec(fragment).unwrap();
            sender.send(NodeId::new(2), &bytes).unwrap();
        }
        network.lock().unwrap().advance(1);

        let mut reassembler = FragmentReassembler::new();
        let mut result = None;
        while let Some(packet) = receiver.receive() {
            let envelope: Envelope = postcard::from_bytes(&packet.payload).unwrap();
            assert!(envelope.verify().is_ok());
            if let Some(complete) = reassembler.accept(&envelope) {
                result = Some(complete);
            }
        }
        assert_eq!(result, Some(payload));
    }

    #[test]
    fn an_empty_payload_still_produces_exactly_one_fragment() {
        let fragments = fragment_test_message(&[], 10);
        assert_eq!(fragments.len(), 1);
        assert_eq!(fragments[0].fragment_count, 1);

        let mut reassembler = FragmentReassembler::new();
        assert_eq!(reassembler.accept(&fragments[0]), Some(Vec::new()));
    }
}
