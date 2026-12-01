//! `genesis cluster-health`: a read-only view of Raft cluster health
//! derived entirely from this node's own `RaftMetrics` — no new wire
//! protocol, same scoping as `status_command` (see lib.rs's module doc).
//!
//! What "health" means here, concretely:
//! - No known leader at all -> `QuorumStatus::Lost`. A leader can only be
//!   elected/maintained by a majority, so its absence is itself a strong
//!   signal, not an inference we're making up.
//! - A known leader, and (if *we are* the leader) every voter's
//!   replicated log position is within `replication_lag_threshold` of
//!   our own `last_log_index` -> `QuorumStatus::Intact`.
//! - A known leader, and we're the leader, but one or more voters are
//!   lagging/never-replicated beyond the threshold, while a majority
//!   remains responsive -> `QuorumStatus::Degraded`, naming exactly
//!   which voters are unresponsive.
//! - A known leader, and we're the leader, but too few voters remain
//!   responsive for a majority -> `QuorumStatus::Lost` (this should be
//!   rare to observe from a *leader*, since losing a majority of
//!   responsive followers tends to cost it leadership too, but it's a
//!   real transient window, not an impossible state).
//! - A known leader, but we're *not* the leader: we have no replication
//!   visibility into other nodes at all. Reporting anything about
//!   individual voters here would be fabricated, not derived -- so
//!   `unresponsive_voters` is `None` (unknown), and quorum is reported
//!   `Intact` on the honest-but-limited basis that a leader exists.

use openraft::{BasicNode, RaftMetrics, ServerState};
use std::collections::BTreeSet;

pub type Metrics = RaftMetrics<u64, BasicNode>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuorumStatus {
    Intact,
    Degraded,
    Lost,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClusterHealthReport {
    pub this_node_id: u64,
    pub this_node_role: ServerState,
    pub current_leader: Option<u64>,
    pub voters: BTreeSet<u64>,
    pub learners: BTreeSet<u64>,
    /// `None` means "unknown" (we're not the leader, so we have no
    /// replication visibility into other nodes) -- never fabricated.
    pub unresponsive_voters: Option<BTreeSet<u64>>,
    pub quorum: QuorumStatus,
}

/// How far behind the leader's `last_log_index` a voter's replicated
/// position may fall before being considered unresponsive rather than
/// merely "catching up." Exposed as a parameter (not hardcoded) because
/// the right value depends on write rate, which this module has no
/// opinion about.
pub fn cluster_health(metrics: &Metrics, replication_lag_threshold: u64) -> ClusterHealthReport {
    let voters: BTreeSet<u64> = metrics.membership_config.voter_ids().collect();
    let learners: BTreeSet<u64> = metrics
        .membership_config
        .nodes()
        .map(|(id, _)| *id)
        .filter(|id| !voters.contains(id))
        .collect();

    // `metrics.current_leader` reflects this node's last *committed*
    // vote, not current reachability (see openraft's `current_leader()`
    // doc comment: it keeps returning the old leader until a NEW vote
    // commits, which never happens while this node is campaigning
    // without reaching a majority). A node stuck in `Candidate` state is
    // actively telling us it has lost contact with that "current"
    // leader and is trying to replace it -- treat that as the
    // authoritative "no working leader" signal, overriding whatever
    // stale `current_leader` still says.
    // A node stuck in `Candidate` state has no usable leader regardless of
    // what `current_leader` still says (see doc comment above), so both
    // "no leader at all" and "actively campaigning" collapse to the same
    // `Lost` report.
    if metrics.state == ServerState::Candidate || metrics.current_leader.is_none() {
        return ClusterHealthReport {
            this_node_id: metrics.id,
            this_node_role: metrics.state,
            current_leader: None,
            voters,
            learners,
            unresponsive_voters: None,
            quorum: QuorumStatus::Lost,
        };
    }

    let leader = metrics
        .current_leader
        .expect("checked above: state is not Candidate and current_leader is Some");

    let unresponsive_voters = metrics.replication.as_ref().map(|replication| {
        let last_log_index = metrics.last_log_index.unwrap_or(0);
        voters
            .iter()
            .copied()
            .filter(|voter| *voter != metrics.id)
            .filter(|voter| {
                let replicated_index = replication.get(voter).and_then(|log_id| log_id.as_ref());
                match replicated_index {
                    None => true,
                    Some(log_id) => {
                        last_log_index.saturating_sub(log_id.index) > replication_lag_threshold
                    }
                }
            })
            .collect::<BTreeSet<_>>()
    });

    let quorum = match &unresponsive_voters {
        None => QuorumStatus::Intact,
        Some(unresponsive) if unresponsive.is_empty() => QuorumStatus::Intact,
        Some(unresponsive) => {
            let responsive_count = voters.len().saturating_sub(unresponsive.len());
            let majority = voters.len() / 2 + 1;
            if responsive_count >= majority {
                QuorumStatus::Degraded
            } else {
                QuorumStatus::Lost
            }
        }
    };

    ClusterHealthReport {
        this_node_id: metrics.id,
        this_node_role: metrics.state,
        current_leader: Some(leader),
        voters,
        learners,
        unresponsive_voters,
        quorum,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openraft::{LogId, Membership, StoredMembership};
    use std::collections::BTreeMap;

    fn membership(voters: &[u64], learners: &[u64]) -> StoredMembership<u64, BasicNode> {
        let mut nodes = BTreeMap::new();
        for &id in voters.iter().chain(learners) {
            nodes.insert(id, BasicNode::default());
        }
        let voter_set: BTreeSet<u64> = voters.iter().copied().collect();
        StoredMembership::new(None, Membership::new(vec![voter_set], nodes))
    }

    fn log_id(index: u64) -> LogId<u64> {
        LogId::new(openraft::CommittedLeaderId::new(1, 0), index)
    }

    fn base_metrics(id: u64) -> Metrics {
        let mut m = Metrics::new_initial(id);
        m.membership_config = std::sync::Arc::new(membership(&[1, 2, 3, 4, 5], &[6]));
        m
    }

    #[test]
    fn a_stale_committed_vote_for_a_dead_leader_while_actively_campaigning_is_reported_as_lost() {
        // Regression test: openraft's `current_leader()` reflects the
        // last *committed* vote, which keeps pointing at an old,
        // now-unreachable leader for as long as this node fails to get
        // a NEW vote committed (e.g. stuck in a minority partition).
        // A naive `current_leader.is_some() => healthy` check is wrong;
        // `state == Candidate` is the real signal that this node has
        // given up on that stale leader and is trying to replace it.
        let mut metrics = base_metrics(2);
        metrics.state = ServerState::Candidate;
        metrics.current_leader = Some(1); // stale: from before node 1 died
        metrics.replication = None;

        let report = cluster_health(&metrics, 10);
        assert_eq!(
            report.quorum,
            QuorumStatus::Lost,
            "a campaigning node must never report a stale leader as healthy"
        );
        assert_eq!(report.current_leader, None);
    }

    #[test]
    fn no_known_leader_is_reported_as_quorum_lost() {
        let metrics = base_metrics(2);
        let report = cluster_health(&metrics, 10);
        assert_eq!(report.quorum, QuorumStatus::Lost);
        assert_eq!(report.current_leader, None);
        assert_eq!(report.unresponsive_voters, None);
    }

    #[test]
    fn a_follower_with_a_known_leader_reports_intact_with_unknown_peer_visibility() {
        let mut metrics = base_metrics(2);
        metrics.state = ServerState::Follower;
        metrics.current_leader = Some(1);
        // Followers never populate `replication` -- only the leader does.
        metrics.replication = None;

        let report = cluster_health(&metrics, 10);
        assert_eq!(report.quorum, QuorumStatus::Intact);
        assert_eq!(report.current_leader, Some(1));
        assert_eq!(
            report.unresponsive_voters, None,
            "a non-leader has no replication visibility into other nodes; must not fabricate an empty set"
        );
    }

    #[test]
    fn a_leader_with_every_voter_caught_up_reports_fully_intact() {
        let mut metrics = base_metrics(1);
        metrics.state = ServerState::Leader;
        metrics.current_leader = Some(1);
        metrics.last_log_index = Some(100);
        let mut replication = BTreeMap::new();
        for voter in [2, 3, 4, 5] {
            replication.insert(voter, Some(log_id(100)));
        }
        metrics.replication = Some(replication);

        let report = cluster_health(&metrics, 10);
        assert_eq!(report.quorum, QuorumStatus::Intact);
        assert_eq!(report.unresponsive_voters, Some(BTreeSet::new()));
    }

    #[test]
    fn a_leader_with_one_lagging_voter_but_majority_responsive_reports_degraded() {
        let mut metrics = base_metrics(1);
        metrics.state = ServerState::Leader;
        metrics.current_leader = Some(1);
        metrics.last_log_index = Some(100);
        let mut replication = BTreeMap::new();
        replication.insert(2, Some(log_id(100)));
        replication.insert(3, Some(log_id(100)));
        replication.insert(4, Some(log_id(100)));
        replication.insert(5, Some(log_id(1))); // way behind -> unresponsive
        metrics.replication = Some(replication);

        let report = cluster_health(&metrics, 10);
        assert_eq!(report.quorum, QuorumStatus::Degraded);
        assert_eq!(report.unresponsive_voters, Some([5].into_iter().collect()));
    }

    #[test]
    fn a_leader_whose_voters_never_replicated_at_all_treats_them_as_unresponsive() {
        let mut metrics = base_metrics(1);
        metrics.state = ServerState::Leader;
        metrics.current_leader = Some(1);
        metrics.last_log_index = Some(100);
        let mut replication = BTreeMap::new();
        replication.insert(2, Some(log_id(100)));
        replication.insert(3, Some(log_id(100)));
        replication.insert(4, Some(log_id(100)));
        replication.insert(5, None); // never replicated
        metrics.replication = Some(replication);

        let report = cluster_health(&metrics, 10);
        assert_eq!(report.unresponsive_voters, Some([5].into_iter().collect()));
    }

    #[test]
    fn a_leader_with_a_minority_of_responsive_voters_reports_quorum_lost_not_degraded() {
        let mut metrics = base_metrics(1);
        metrics.state = ServerState::Leader;
        metrics.current_leader = Some(1);
        metrics.last_log_index = Some(100);
        let mut replication = BTreeMap::new();
        // Only 1 (self) + voter 2 responsive out of 5 voters -> no majority.
        replication.insert(2, Some(log_id(100)));
        replication.insert(3, Some(log_id(1)));
        replication.insert(4, Some(log_id(1)));
        replication.insert(5, Some(log_id(1)));
        metrics.replication = Some(replication);

        let report = cluster_health(&metrics, 10);
        assert_eq!(report.quorum, QuorumStatus::Lost);
    }

    #[test]
    fn learners_are_reported_separately_from_voters_and_never_affect_quorum() {
        let mut metrics = base_metrics(1);
        metrics.state = ServerState::Leader;
        metrics.current_leader = Some(1);
        metrics.last_log_index = Some(100);
        let mut replication = BTreeMap::new();
        for voter in [2, 3, 4, 5] {
            replication.insert(voter, Some(log_id(100)));
        }
        replication.insert(6, None); // learner never replicated -- irrelevant to quorum
        metrics.replication = Some(replication);

        let report = cluster_health(&metrics, 10);
        assert_eq!(report.learners, [6].into_iter().collect());
        assert_eq!(report.quorum, QuorumStatus::Intact);
        assert!(
            !report.unresponsive_voters.as_ref().unwrap().contains(&6),
            "a lagging learner must never be reported as an unresponsive voter"
        );
    }
}
