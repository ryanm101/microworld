//! Drives a migration transaction's two sides. The source side issues
//! the ownership-decision commands and transfers the payload; the
//! destination side, once it actually receives the payload, advances
//! the transaction the rest of the way. Neither side ever assumes
//! success — every step reads back the real replicated state or the
//! real transport delivery queue before advancing, so an interrupted
//! transfer simply stalls (safely) rather than completing on faith.

use crate::protocol::{issue_migration_command, MigrationError};
use consensus::{ManagementCommand, ManagementState, MigrationTransactionState, TypeConfig};
use identifiers::NodeId;
use openraft::Raft;
use platform_api::Transport;
use transport::ReliableChannel;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceOutcome {
    /// The payload has been (re)sent and/or the replicated state hasn't
    /// yet shown the destination activating — nothing more to do this
    /// call.
    AwaitingDestinationActivation,
    /// `FinalizeMigrationSource` has succeeded (or the transaction was
    /// already finalised on an earlier call): the source may drop its
    /// local copy of the individual now.
    Finalised,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationCoordinator {
    pub transaction_id: u64,
    pub individual_id: u64,
    pub source_region: u64,
    pub destination_region: u64,
    /// The node this transaction's payload is sent *from*. The
    /// destination side uses this to pick its own message out of a
    /// channel that may carry other transactions' traffic too — see
    /// `drive_destination`.
    pub source_node: NodeId,
    pub destination_node: NodeId,
    /// The transport-layer message id used for the payload transfer.
    /// Caller-chosen; must be unique per transaction on this channel.
    pub message_id: u64,
}

impl MigrationCoordinator {
    /// Advances the source side by exactly as much as is currently
    /// possible. Safe to call every tick: each step either no-ops
    /// (already done) or progresses by one step, never more.
    pub async fn drive_source<T: Transport>(
        &self,
        raft: &Raft<TypeConfig>,
        channel: &mut ReliableChannel<T>,
        payload: &[u8],
        current_state: &ManagementState,
    ) -> Result<SourceOutcome, MigrationError> {
        issue_migration_command(
            raft,
            ManagementCommand::RequestMigration {
                transaction_id: self.transaction_id,
                individual_id: self.individual_id,
                source_region: self.source_region,
                destination_region: self.destination_region,
            },
        )
        .await?;
        issue_migration_command(
            raft,
            ManagementCommand::FreezeMigrationSource {
                transaction_id: self.transaction_id,
            },
        )
        .await?;

        let state = current_state
            .migrations
            .get(&self.transaction_id)
            .map(|t| t.state);

        let destination_has_payload = matches!(
            state,
            Some(MigrationTransactionState::DestinationPrepared)
                | Some(MigrationTransactionState::Committed)
                | Some(MigrationTransactionState::DestinationActivated)
                | Some(MigrationTransactionState::SourceFinalised)
        );

        if !destination_has_payload {
            // Only kick off the send once; `ReliableChannel::advance`
            // handles retries on its own schedule from here. Re-sending
            // on every call would reset its retry timer and could
            // starve delivery under loss. If a duplicate ever did slip
            // through anyway, A2.5's dedup cache absorbs it harmlessly —
            // this guard is an efficiency measure, not a correctness
            // requirement.
            if !channel.has_pending_outbound(self.destination_node, self.message_id) {
                channel.send(self.destination_node, self.message_id, payload);
            }
            return Ok(SourceOutcome::AwaitingDestinationActivation);
        }

        match state {
            Some(MigrationTransactionState::DestinationActivated) => {
                issue_migration_command(
                    raft,
                    ManagementCommand::FinalizeMigrationSource {
                        transaction_id: self.transaction_id,
                    },
                )
                .await?;
                Ok(SourceOutcome::Finalised)
            }
            Some(MigrationTransactionState::SourceFinalised) => Ok(SourceOutcome::Finalised),
            _ => Ok(SourceOutcome::AwaitingDestinationActivation),
        }
    }

    /// Advances the destination side: if *this transaction's* payload
    /// has arrived on `channel` (and only then), prepares/commits/
    /// activates and returns the received bytes. Returns `Ok(None)` if
    /// nothing matching has arrived yet — the destination genuinely
    /// cannot do anything before that, there is no state to advance
    /// speculatively.
    ///
    /// Matches strictly on `source_node`/`message_id` rather than
    /// taking whatever is next in the channel's queue: `channel` may be
    /// shared by several concurrent migration transactions (or carry
    /// unrelated application traffic), and consuming the wrong message
    /// would let one transaction activate using another's payload.
    /// Non-matching messages are left in the queue for their actual
    /// owner, never dropped.
    pub async fn drive_destination<T: Transport>(
        &self,
        raft: &Raft<TypeConfig>,
        channel: &mut ReliableChannel<T>,
    ) -> Result<Option<Vec<u8>>, MigrationError> {
        if !channel.has_matching_inbound(self.source_node, self.message_id) {
            return Ok(None);
        }
        // Only check presence above, don't consume yet: these commands
        // are idempotent (a retried/already-completed step is a safe
        // no-op), so if any of them fails, the next call to this
        // function will see the same message still queued and retry
        // from wherever it left off. Removing the message before these
        // commands succeeded would lose the payload permanently on any
        // mid-sequence failure, with no way to recover it.
        issue_migration_command(
            raft,
            ManagementCommand::PrepareMigrationDestination {
                transaction_id: self.transaction_id,
            },
        )
        .await?;
        issue_migration_command(
            raft,
            ManagementCommand::CommitMigration {
                transaction_id: self.transaction_id,
            },
        )
        .await?;
        issue_migration_command(
            raft,
            ManagementCommand::ActivateMigrationDestination {
                transaction_id: self.transaction_id,
            },
        )
        .await?;
        let delivered = channel
            .try_receive_matching(self.source_node, self.message_id)
            .expect(
                "presence was just confirmed above and nothing else can drain this channel \
                 within one coordinator call",
            );
        Ok(Some(delivered.payload))
    }
}
