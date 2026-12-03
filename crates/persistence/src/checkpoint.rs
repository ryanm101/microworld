use identifiers::{CheckpointId, WorldId};
use identifiers::{IndividualId, RegionId};
use protocol::crc32;

/// `Checkpoint`'s own Rust-level field shape hasn't changed since Phase
/// A (it's still an opaque, checksummed `payload: Vec<u8>` envelope) —
/// but `schema_version` does double duty as the discriminator for what
/// convention `payload`'s *bytes* follow, so old infra-only checkpoints
/// stay distinguishable from population-inclusive ones without any
/// payload-sniffing (postcard isn't self-describing; sniffing would be
/// unsafe). A checkpoint stamped `INFRA_ONLY_SCHEMA_VERSION` has
/// `payload` = raw serialized `ManagementState` bytes, unchanged from
/// Phase A. A checkpoint stamped `POPULATION_SCHEMA_VERSION` has
/// `payload` = a serialized [`RegionalPayload`] (see below), which
/// itself still carries the management state bytes plus a population.
pub const INFRA_ONLY_SCHEMA_VERSION: u16 = 1;

/// Deprecated alias for [`INFRA_ONLY_SCHEMA_VERSION`] — kept so
/// `Checkpoint::new`'s existing Phase A call sites (and their stamped
/// bytes) are untouched by this change.
pub const CHECKPOINT_SCHEMA_VERSION: u16 = INFRA_ONLY_SCHEMA_VERSION;

/// `payload` is a serialized [`RegionalPayload`] — introduced in Phase
/// B (B4.4) to additively carry individual/brain/genome/memory state
/// alongside the management state, without changing
/// [`INFRA_ONLY_SCHEMA_VERSION`]'s meaning or breaking any checkpoint
/// already written under it.
pub const POPULATION_SCHEMA_VERSION: u16 = 2;

/// A regional (or, for infra-only state, world-level) checkpoint: an
/// opaque, schema-versioned, checksummed snapshot. `payload` is whatever
/// the caller needs restorable — for Phase A that's the serialized
/// `ManagementState`; later phases append population state to it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Checkpoint {
    pub schema_version: u16,
    pub checkpoint_id: CheckpointId,
    pub world_id: WorldId,
    pub captured_tick: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckpointError {
    #[error("checksum mismatch: expected {expected:#010x}, computed {computed:#010x} — the checkpoint is corrupt")]
    ChecksumMismatch { expected: u32, computed: u32 },
    #[error("schema version {found} is not supported here (supported: {supported:?})")]
    UnsupportedSchemaVersion { found: u16, supported: Vec<u16> },
    #[error("failed to decode checkpoint bytes: {message}")]
    Decode { message: String },
    #[error(
        "checkpoint is schema version {found}, not {POPULATION_SCHEMA_VERSION} — it has no population payload to decode"
    )]
    NotAPopulationCheckpoint { found: u16 },
}

/// All schema versions this build knows how to decode. Order doesn't
/// matter; this is a membership check, not a range.
const SUPPORTED_SCHEMA_VERSIONS: [u16; 2] = [INFRA_ONLY_SCHEMA_VERSION, POPULATION_SCHEMA_VERSION];

impl Checkpoint {
    /// Builds an infra-only checkpoint, `payload` being exactly the raw
    /// bytes the caller passes (Phase A's original, unchanged
    /// behavior — e.g. serialized `ManagementState`).
    pub fn new(
        checkpoint_id: CheckpointId,
        world_id: WorldId,
        captured_tick: u64,
        payload: Vec<u8>,
    ) -> Self {
        Self {
            schema_version: INFRA_ONLY_SCHEMA_VERSION,
            checkpoint_id,
            world_id,
            captured_tick,
            payload,
        }
    }

    /// Builds a population-inclusive checkpoint: `payload` is a
    /// serialized [`RegionalPayload`] wrapping both the management
    /// state bytes and the population, stamped
    /// [`POPULATION_SCHEMA_VERSION`] so a reader knows how to interpret
    /// `payload` without guessing.
    ///
    /// Carries an honest, empty [`RegionChronicleSnapshot`] (derived
    /// from `population`'s first individual's region, or
    /// [`RegionId::new(0)`] for an empty population) — callers that
    /// have a real chronicle snapshot to attach should use
    /// [`Checkpoint::new_with_population_and_chronicle`] instead. Kept
    /// as a separate, unchanged-signature constructor specifically so
    /// every pre-existing call site across this workspace (tests,
    /// `observatory-api`'s seed fixtures, etc.) keeps compiling and
    /// decoding exactly as before — see
    /// `SPEC-discovery-and-chronicle.md`'s gap-closing checkpoint task,
    /// which deliberately scoped only `region-node`'s *real* checkpoint-
    /// writing call sites to the new chronicle-carrying path, not every
    /// test fixture in the workspace.
    pub fn new_with_population(
        checkpoint_id: CheckpointId,
        world_id: WorldId,
        captured_tick: u64,
        management_state: Vec<u8>,
        population: Vec<IndividualRecord>,
    ) -> Self {
        let region = population
            .first()
            .map(|record| record.region)
            .unwrap_or(RegionId::new(0));
        Self::new_with_population_and_chronicle(
            checkpoint_id,
            world_id,
            captured_tick,
            management_state,
            population,
            RegionChronicleSnapshot::empty(region),
        )
    }

    /// Like [`Checkpoint::new_with_population`], but with an explicit
    /// [`RegionChronicleSnapshot`] — the real derived era/social-
    /// dynamics/population-label/event-log a caller computed at
    /// checkpoint-write time (see that struct's doc comment). This is
    /// the constructor `region-node`'s real checkpoint-writing call
    /// sites use.
    pub fn new_with_population_and_chronicle(
        checkpoint_id: CheckpointId,
        world_id: WorldId,
        captured_tick: u64,
        management_state: Vec<u8>,
        population: Vec<IndividualRecord>,
        chronicle: RegionChronicleSnapshot,
    ) -> Self {
        let regional_payload = RegionalPayload {
            management_state,
            population,
            chronicle,
        };
        let payload =
            postcard::to_allocvec(&regional_payload).expect("RegionalPayload always serializes");
        Self {
            schema_version: POPULATION_SCHEMA_VERSION,
            checkpoint_id,
            world_id,
            captured_tick,
            payload,
        }
    }

    /// Decodes `payload` as a [`RegionalPayload`] — only valid when
    /// `schema_version == POPULATION_SCHEMA_VERSION`; an infra-only
    /// checkpoint has nothing to decode here and returns
    /// [`CheckpointError::NotAPopulationCheckpoint`] rather than
    /// attempting to sniff `payload`'s bytes (unsafe: postcard isn't
    /// self-describing).
    ///
    /// Tries the current [`RegionalPayload`] shape first (management
    /// state + population + chronicle snapshot, with
    /// SPEC-energy-and-nutrition.md's `energy_capacity`-bearing
    /// `biology::BiologicalState`), then falls back through each older
    /// generation in turn: [`RegionalPayloadV3`] (same shape, but
    /// individuals predate `energy_capacity`), [`RegionalPayloadV2`]
    /// (predates the chronicle field too), then [`RegionalPayloadV1`]
    /// (the pre-Task-D1.2 shape, before `IndividualRecord::held_object`
    /// existed either) — see `RegionalPayloadV1`'s doc comment for why a
    /// bare `#[serde(default)]` on a new trailing field alone does
    /// **not** achieve backward compatibility on its own with postcard's
    /// wire format, unlike a self-describing format such as JSON. Each
    /// fallback is safe to attempt here specifically *because*
    /// `Checkpoint::from_bytes` already verified this payload's bytes
    /// against the embedded CRC-32 before this method is ever reached —
    /// a first-shape decode failure on checksum-verified bytes means
    /// "this is genuinely an older shape," not "these bytes are
    /// corrupt."
    pub fn decode_population(&self) -> Result<RegionalPayload, CheckpointError> {
        if self.schema_version != POPULATION_SCHEMA_VERSION {
            return Err(CheckpointError::NotAPopulationCheckpoint {
                found: self.schema_version,
            });
        }
        if let Ok(payload) = postcard::from_bytes::<RegionalPayload>(&self.payload) {
            return Ok(payload);
        }
        if let Ok(payload) = postcard::from_bytes::<RegionalPayloadV3>(&self.payload) {
            return Ok(payload.into());
        }
        if let Ok(payload) = postcard::from_bytes::<RegionalPayloadV2>(&self.payload) {
            return Ok(RegionalPayload::from(RegionalPayloadV3::from(payload)));
        }
        postcard::from_bytes::<RegionalPayloadV1>(&self.payload)
            .map(|v1| RegionalPayload::from(RegionalPayloadV3::from(RegionalPayloadV2::from(v1))))
            .map_err(|err| CheckpointError::Decode {
                message: err.to_string(),
            })
    }

    /// Serializes to `postcard` bytes with a trailing little-endian
    /// CRC-32 covering everything before it.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut body = postcard::to_allocvec(self).expect("Checkpoint always serializes");
        let checksum = crc32(&body);
        body.extend_from_slice(&checksum.to_le_bytes());
        body
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CheckpointError> {
        if bytes.len() < 4 {
            return Err(CheckpointError::Decode {
                message: "too short to contain a trailing checksum".to_string(),
            });
        }
        let (body, checksum_bytes) = bytes.split_at(bytes.len() - 4);
        let expected = u32::from_le_bytes(
            checksum_bytes
                .try_into()
                .expect("split_at(len - 4) always yields a 4-byte tail"),
        );
        let computed = crc32(body);
        if expected != computed {
            return Err(CheckpointError::ChecksumMismatch { expected, computed });
        }

        let checkpoint: Checkpoint =
            postcard::from_bytes(body).map_err(|err| CheckpointError::Decode {
                message: err.to_string(),
            })?;

        if !SUPPORTED_SCHEMA_VERSIONS.contains(&checkpoint.schema_version) {
            return Err(CheckpointError::UnsupportedSchemaVersion {
                found: checkpoint.schema_version,
                supported: SUPPORTED_SCHEMA_VERSIONS.to_vec(),
            });
        }

        Ok(checkpoint)
    }
}

/// The checksum a [`crate::RegionCheckpointRef`] should record for a
/// region's checkpoint bytes, and what [`crate::verify_region_checkpoint`]
/// recomputes to check against it — the manifest's external record of
/// "these are the exact bytes I approved for this region", which
/// `from_bytes`'s internal self-check alone cannot provide: a
/// different-but-internally-valid checkpoint (e.g. the wrong backup
/// file, or a tampered one with its own freshly-computed internal CRC)
/// passes `from_bytes` while still not being what the manifest recorded.
///
/// Deliberately computed over `checkpoint_bytes` *excluding* the
/// trailing 4-byte embedded CRC that `to_bytes` appends — **not** over
/// the full buffer. CRC-32 has a well-known property that computing a
/// CRC over `(data || CRC(data))` always yields the same fixed constant
/// regardless of `data`'s content (appending a message's own CRC to
/// itself makes the combined polynomial exactly divisible). Checksumming
/// the full `to_bytes()` output — body plus its own embedded CRC —
/// would silently produce that same constant for every valid checkpoint
/// no matter what it contains, making this check a no-op that always
/// "passes" against itself. Checksumming the body alone avoids that
/// trap and genuinely varies with content, exactly like the internal
/// check `from_bytes` already performs.
pub fn content_checksum(checkpoint_bytes: &[u8]) -> u32 {
    let body_len = checkpoint_bytes.len().saturating_sub(4);
    crc32(&checkpoint_bytes[..body_len])
}

/// One individual's full checkpointable acquired+inherited state
/// (SPEC-survival-learning.md §13.2/B4.4): identity, phenotype,
/// biological state, genealogy, brain, and the two memory systems with
/// real long-term value.
///
/// Deliberately **not included**:
/// - A separate `genome` field — `genome::Genome` is isomorphic to
///   `biology::Traits` (`Genome::from_traits`/`to_traits` are a lossless
///   bijection), so storing `traits` already lets a restored individual
///   reproduce correctly; a redundant second copy would only be able to
///   drift from `traits`, never usefully differ from it.
/// - `memory::WorkingMemory` — purely short-term, per-tick scratch
///   context (recent observations/actions), not the kind of
///   accumulated-over-a-lifetime state the source spec's "memories"
///   checkpoint requirement is about. Losing it across a
///   pause/checkpoint/restore cycle is an accepted, documented scope
///   limit, not an oversight.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct IndividualRecord {
    pub id: IndividualId,
    pub region: RegionId,
    /// The individual's tile position in the shared global coordinate
    /// space (`geography::region_origin` maps a region to its origin in
    /// this same space). Added for the observatory's spatial rendering
    /// — previously no checkpoint captured where an individual actually
    /// was, only its biological/cognitive state.
    pub position: geography::GlobalPosition,
    pub traits: biology::Traits,
    pub biology: biology::BiologicalState,
    /// `None` for a founder (no parents); `Some` for anyone born during
    /// the simulation.
    pub genealogy: Option<reproduction::Genealogy>,
    pub brain: brain_api::BrainSnapshot,
    pub associative_memory: memory::AssociativeMemory,
    pub spatial_memory: memory::SpatialMemory,
    /// What this individual was holding at checkpoint time, if
    /// anything (`simulation_core::SimIndividual::held_object` —
    /// SPEC-discovery-and-chronicle.md Task D1.2). Real
    /// `materials::MaterialProperties`, never a `ToolKind` enum.
    ///
    /// Added additively to this struct under the *same*
    /// `POPULATION_SCHEMA_VERSION` (`2`) — no schema-version bump.
    /// Unlike a self-describing format, postcard does **not** make a
    /// bare `#[serde(default)]` on a new trailing field sufficient on
    /// its own for backward compatibility: decoding an old (pre-this-
    /// field) checkpoint directly into this struct still fails with a
    /// generic "ran out of buffer" error rather than defaulting,
    /// because postcard's struct decoding has no self-describing
    /// "field absent" signal to trigger `#[serde(default)]`'s fallback
    /// (verified directly — see this file's
    /// `a_pre_held_object_population_checkpoint_still_decodes_with_a_none_held_object`
    /// test, which failed exactly that way before
    /// [`RegionalPayloadV1`]'s fallback decode path was added).
    /// `Checkpoint::decode_population` is what actually restores
    /// backward compatibility, by falling back to
    /// [`RegionalPayloadV1`] when the current shape fails to decode.
    pub held_object: Option<materials::MaterialProperties>,
}

/// What a [`POPULATION_SCHEMA_VERSION`] checkpoint's `payload` actually
/// contains: the same management-state bytes an infra-only checkpoint
/// would have carried, plus the population, plus (as of
/// SPEC-discovery-and-chronicle.md's gap-closing checkpoint task) a
/// derived [`RegionChronicleSnapshot`]. `population` is simply empty
/// for a world that has no individuals yet (e.g. right after Phase B's
/// crates land but before any are spawned) — an empty population is
/// still meaningfully different from an infra-only checkpoint, because
/// `schema_version` already told the reader to expect this shape.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RegionalPayload {
    pub management_state: Vec<u8>,
    pub population: Vec<IndividualRecord>,
    /// Derived chronicle state at checkpoint time — deliberately the
    /// *current computed values* only (era, social dynamics, population
    /// label, the real bounded event log), never the raw rolling-window
    /// accumulators (`chronicle::ResourceUsageWindow`/
    /// `chronicle::SelfNamingWindow`) that produced them: persisting
    /// those would mean persisting unbounded history, which this task
    /// explicitly scoped out. See [`RegionChronicleSnapshot`]'s own doc
    /// comment for exactly what's carried and why.
    pub chronicle: RegionChronicleSnapshot,
}

/// The derived chronicle snapshot one region's checkpoint carries —
/// SPEC-discovery-and-chronicle.md's gap-closing checkpoint task.
/// `crates/chronicle` only ever reads simulation state (see its own
/// "Architectural invariant" doc comment); this struct is the opposite
/// direction entirely — it's what `region-node` (the caller that owns
/// chronicle's live accumulator state) computes *from* chronicle's
/// read-only types and hands to `persistence` to serialize, not
/// something chronicle itself writes. `chronicle` itself never
/// depends on `persistence` (see its `Cargo.toml`'s architectural
/// test) — this dependency only runs the other way.
///
/// Every field here is a real, already-computed value, never a raw
/// accumulator:
/// - `current_era`/`population_label` are the current classification of
///   a live `chronicle::ResourceUsageWindow`/`chronicle::SelfNamingWindow`
///   at checkpoint time (`.classify()`/`chronicle::population_label`),
///   not the window's own history.
/// - `current_dynamics` is `chronicle::measure_social_dynamics`'s
///   output against whatever real data the caller has — see
///   `region-node`'s `RegionPopulation::chronicle_snapshot` for the
///   honest limitation this currently has (no live
///   `social::InteractionHistory` call site yet, so the interaction-
///   count half is a real zero-interaction default; only
///   `resource_inequality` is backed by real per-individual
///   `BiologicalState::carried_resources()` data).
/// - `event_log` is the real, already-bounded `chronicle::EventLog`
///   itself (small and serializable by construction — see its own doc
///   comment), not a derived summary of it.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RegionChronicleSnapshot {
    pub current_era: chronicle::Era,
    pub current_dynamics: chronicle::SocialDynamics,
    pub population_label: chronicle::PopulationLabel,
    pub event_log: chronicle::EventLog,
}

impl RegionChronicleSnapshot {
    /// An honest, zero-evidence snapshot for `region` — used both as
    /// the default a fresh checkpoint-less population would have, and
    /// as [`Checkpoint::decode_population`]'s backward-compatibility
    /// fallback for a checkpoint written before this field existed (see
    /// [`RegionalPayloadV2`]'s doc comment). Not a fabricated value:
    /// "no evidence observed yet" is the honest reading of "nothing was
    /// ever recorded," the same convention
    /// `chronicle::ResourceUsageWindow`/`chronicle::SelfNamingWindow`
    /// already use for an empty window.
    pub fn empty(region: RegionId) -> Self {
        Self {
            current_era: chronicle::Era::NoToolUse,
            current_dynamics: chronicle::SocialDynamics {
                cooperation_rate: 0.0,
                aggression_rate: 0.0,
                resource_inequality: 0.0,
                total_interactions: 0,
            },
            population_label: chronicle::PopulationLabel::Default(region),
            event_log: chronicle::EventLog::new(chronicle::EventLogConfig::default()),
        }
    }
}

/// The exact shape `biology::BiologicalState` had before
/// SPEC-energy-and-nutrition.md added `energy_capacity` — same fields,
/// same order, nothing else changed. Exists purely as a decode-time
/// fallback target: unlike `held_object` (added to `IndividualRecord`,
/// one level up), `energy_capacity` was added to `BiologicalState`
/// itself, so every older frozen shim that embeds a `biology` field
/// (`IndividualRecordV1` below, and the pre-energy-and-nutrition
/// `IndividualRecordV2`) must embed *this* shape instead of the live
/// `biology::BiologicalState` type — otherwise those "frozen" shims
/// would silently inherit `BiologicalState`'s current shape and stop
/// being faithful decode targets for the genuinely old bytes they
/// exist to represent. Converts into today's `BiologicalState` via
/// [`biology::BiologicalState::from_checkpoint_fields`], which exists
/// specifically for this (its own doc comment explains why the public
/// mutator API can't do this reconstruction honestly for a retained
/// corpse). `energy_capacity: 1.0` is the honest default for a
/// checkpoint written before the field existed at all: every
/// checkpoint-writing individual that predates this spec was, by
/// construction, never subject to capacity depletion in the first
/// place, so "full ceiling" is what their own history actually implies
/// — not a guess, and not `0.0` (which would misrepresent them as
/// already starved to death on restore). Never constructed directly by
/// anything that writes a *new* checkpoint — only `Deserialize`d, as a
/// decode-time fallback.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct BiologicalStateV1 {
    age_ticks: f32,
    sex: biology::Sex,
    health: f32,
    hunger: f32,
    thirst: f32,
    energy: f32,
    temperature: f32,
    pain: f32,
    pleasure: f32,
    pregnant: bool,
    alive: bool,
    carried_resources: f32,
}

impl From<BiologicalStateV1> for biology::BiologicalState {
    fn from(old: BiologicalStateV1) -> Self {
        biology::BiologicalState::from_checkpoint_fields(
            old.age_ticks,
            old.sex,
            old.health,
            old.hunger,
            old.thirst,
            old.energy,
            old.temperature,
            old.pain,
            old.pleasure,
            old.pregnant,
            old.alive,
            old.carried_resources,
            1.0,
        )
    }
}

/// The exact shape [`IndividualRecord`] had before Task D1.2 added
/// `held_object` — same fields, same order, nothing else changed
/// (`biology` has always been [`BiologicalStateV1`] here, not the live
/// type — see that struct's doc comment). Exists purely as
/// [`Checkpoint::decode_population`]'s fallback decode target for a
/// genuinely pre-D1.2 `POPULATION_SCHEMA_VERSION` checkpoint, since
/// postcard's wire format can't make `#[serde(default)]` alone handle a
/// missing trailing field the way a self-describing format could (see
/// [`IndividualRecord::held_object`]'s doc comment). Never constructed
/// directly by anything that writes a *new* checkpoint — only
/// `Deserialize`d, as a decode-time fallback.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct IndividualRecordV1 {
    id: IndividualId,
    region: RegionId,
    position: geography::GlobalPosition,
    traits: biology::Traits,
    biology: BiologicalStateV1,
    genealogy: Option<reproduction::Genealogy>,
    brain: brain_api::BrainSnapshot,
    associative_memory: memory::AssociativeMemory,
    spatial_memory: memory::SpatialMemory,
}

impl From<IndividualRecordV1> for IndividualRecordV2 {
    fn from(old: IndividualRecordV1) -> Self {
        IndividualRecordV2 {
            id: old.id,
            region: old.region,
            position: old.position,
            traits: old.traits,
            biology: old.biology,
            genealogy: old.genealogy,
            brain: old.brain,
            associative_memory: old.associative_memory,
            spatial_memory: old.spatial_memory,
            held_object: None,
        }
    }
}

/// The pre-D1.2 shape of [`RegionalPayload`] — see
/// [`IndividualRecordV1`]'s doc comment for why this exists. Decodes
/// into [`RegionalPayloadV2`] (the next shape forward, not directly
/// into today's [`RegionalPayload`]) — see that type's doc comment for
/// why the conversion chain is staged this way.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct RegionalPayloadV1 {
    management_state: Vec<u8>,
    population: Vec<IndividualRecordV1>,
}

impl From<RegionalPayloadV1> for RegionalPayloadV2 {
    fn from(old: RegionalPayloadV1) -> Self {
        RegionalPayloadV2 {
            management_state: old.management_state,
            population: old.population.into_iter().map(Into::into).collect(),
        }
    }
}

/// The exact shape [`IndividualRecord`] had after Task D1.2 added
/// `held_object` but before SPEC-energy-and-nutrition.md added
/// `energy_capacity` to `BiologicalState` — same fields, same order as
/// today's `IndividualRecord`, except `biology` is
/// [`BiologicalStateV1`] rather than the live `biology::BiologicalState`
/// (see that struct's doc comment for why this level needed its own
/// frozen copy too, not just `IndividualRecordV1`). Never constructed
/// directly by anything that writes a *new* checkpoint — only
/// `Deserialize`d, as a decode-time fallback.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct IndividualRecordV2 {
    id: IndividualId,
    region: RegionId,
    position: geography::GlobalPosition,
    traits: biology::Traits,
    biology: BiologicalStateV1,
    genealogy: Option<reproduction::Genealogy>,
    brain: brain_api::BrainSnapshot,
    associative_memory: memory::AssociativeMemory,
    spatial_memory: memory::SpatialMemory,
    held_object: Option<materials::MaterialProperties>,
}

impl From<IndividualRecordV2> for IndividualRecord {
    fn from(old: IndividualRecordV2) -> Self {
        IndividualRecord {
            id: old.id,
            region: old.region,
            position: old.position,
            traits: old.traits,
            biology: old.biology.into(),
            genealogy: old.genealogy,
            brain: old.brain,
            associative_memory: old.associative_memory,
            spatial_memory: old.spatial_memory,
            held_object: old.held_object,
        }
    }
}

/// The shape [`RegionalPayload`] had before this task added the
/// `chronicle` field — same fields, same order, nothing else changed.
/// Exists purely as [`Checkpoint::decode_population`]'s intermediate
/// fallback decode target for a genuinely pre-chronicle
/// `POPULATION_SCHEMA_VERSION` checkpoint, for the identical reason
/// [`RegionalPayloadV1`] exists for the field before it
/// (`IndividualRecord::held_object`): postcard's wire format can't make
/// `#[serde(default)]` alone handle a missing trailing field the way a
/// self-describing format could (see [`RegionChronicleSnapshot`]'s doc
/// comment and [`IndividualRecord::held_object`]'s). Never constructed
/// directly by anything that writes a *new* checkpoint — only
/// `Deserialize`d, as a decode-time fallback; a genuinely pre-D1.2
/// checkpoint still reaches this shape, just via
/// [`RegionalPayloadV1`]'s own conversion into this type first.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct RegionalPayloadV2 {
    management_state: Vec<u8>,
    population: Vec<IndividualRecordV2>,
}

impl From<RegionalPayloadV2> for RegionalPayloadV3 {
    fn from(old: RegionalPayloadV2) -> Self {
        // The chronicle snapshot's `PopulationLabel::Default` fallback
        // needs *some* `RegionId` — a pre-chronicle checkpoint's own
        // population already carries the real one on every individual
        // record (they're all the same region for this binary), so
        // reuse that rather than guessing; `RegionId::new(0)` only for
        // the degenerate empty-population case, where there is no real
        // region to recover.
        let region = old
            .population
            .first()
            .map(|record| record.region)
            .unwrap_or(RegionId::new(0));
        RegionalPayloadV3 {
            management_state: old.management_state,
            population: old.population,
            chronicle: RegionChronicleSnapshot::empty(region),
        }
    }
}

/// Today's [`RegionalPayload`] shape (management state + population +
/// chronicle snapshot), but with every individual's `biology` still
/// [`BiologicalStateV1`] — i.e. exactly what a real checkpoint written
/// after chronicle-carrying checkpoints existed but before
/// SPEC-energy-and-nutrition.md's `energy_capacity` field looks like.
/// Exists for the identical reason every other `V*` shim in this file
/// exists: postcard's wire format can't make `#[serde(default)]` alone
/// handle a missing trailing field. This is very likely the single
/// most common *real* old-checkpoint shape this project has on disk
/// today (chronicle-carrying checkpoints have existed far longer than
/// this spec), so this fallback — not [`RegionalPayloadV2`]/
/// [`RegionalPayloadV1`] — is the one expected to actually fire in
/// practice. Never constructed directly by anything that writes a *new*
/// checkpoint — only `Deserialize`d, as a decode-time fallback.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct RegionalPayloadV3 {
    management_state: Vec<u8>,
    population: Vec<IndividualRecordV2>,
    chronicle: RegionChronicleSnapshot,
}

impl From<RegionalPayloadV3> for RegionalPayload {
    fn from(old: RegionalPayloadV3) -> Self {
        // Unlike the V1/V2 steps, `chronicle` is already a real,
        // already-derived snapshot here (this generation postdates its
        // introduction) — carried through unchanged, not re-derived.
        // Only `population`'s per-individual `biology` shape needs
        // upgrading (`BiologicalStateV1` -> today's live
        // `biology::BiologicalState`, defaulting `energy_capacity` to
        // `1.0` — see `BiologicalStateV1`'s doc comment for why).
        RegionalPayload {
            management_state: old.management_state,
            population: old.population.into_iter().map(Into::into).collect(),
            chronicle: old.chronicle,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Checkpoint {
        Checkpoint::new(
            CheckpointId::new(1),
            WorldId::new(99),
            42,
            vec![1, 2, 3, 4, 5],
        )
    }

    #[test]
    fn content_checksum_differs_for_checkpoints_with_different_payloads() {
        // Regression test for a real bug: checksumming the *entire*
        // to_bytes() output (body + its own embedded trailing CRC)
        // always produces the same fixed constant regardless of body
        // content — a CRC-32 property (CRC(data || CRC(data)) is
        // content-independent), which silently made this check a no-op.
        let a = Checkpoint::new(CheckpointId::new(1), WorldId::new(1), 10, vec![9, 9, 9]);
        let b = Checkpoint::new(CheckpointId::new(1), WorldId::new(1), 10, vec![1, 2, 3]);
        assert_ne!(
            content_checksum(&a.to_bytes()),
            content_checksum(&b.to_bytes()),
            "two checkpoints differing only in payload must have different content checksums"
        );
    }

    #[test]
    fn content_checksum_is_stable_for_identical_bytes() {
        let bytes = sample().to_bytes();
        assert_eq!(content_checksum(&bytes), content_checksum(&bytes));
    }

    #[test]
    fn a_checkpoint_round_trips_through_bytes_identically() {
        let checkpoint = sample();
        let bytes = checkpoint.to_bytes();
        let decoded = Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, checkpoint);
    }

    #[test]
    fn a_corrupted_byte_in_the_body_is_detected_via_checksum_mismatch() {
        let mut bytes = sample().to_bytes();
        let flip_index = 2; // somewhere in the postcard-encoded body, not the checksum tail
        bytes[flip_index] ^= 0xFF;
        let result = Checkpoint::from_bytes(&bytes);
        assert!(matches!(
            result,
            Err(CheckpointError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn truncated_bytes_fail_to_decode_rather_than_panicking() {
        let bytes = sample().to_bytes();
        let truncated = &bytes[..bytes.len() - 2];
        let result = Checkpoint::from_bytes(truncated);
        assert!(result.is_err());
    }

    #[test]
    fn an_empty_byte_slice_is_rejected_cleanly() {
        let result = Checkpoint::from_bytes(&[]);
        assert!(matches!(result, Err(CheckpointError::Decode { .. })));
    }

    #[test]
    fn a_future_schema_version_is_rejected_even_with_a_correct_checksum() {
        let mut checkpoint = sample();
        // One past the highest version this build knows about — not
        // merely CHECKPOINT_SCHEMA_VERSION + 1, since POPULATION_SCHEMA_VERSION
        // now legitimately occupies that slot.
        let unsupported = POPULATION_SCHEMA_VERSION + 1;
        checkpoint.schema_version = unsupported;
        let bytes = checkpoint.to_bytes(); // checksum computed over the *bumped* version, so it's "valid" on the wire
        let result = Checkpoint::from_bytes(&bytes);
        assert!(matches!(
            result,
            Err(CheckpointError::UnsupportedSchemaVersion { found, .. }) if found == unsupported
        ));
    }

    fn sample_individual(id: u64) -> IndividualRecord {
        IndividualRecord {
            id: IndividualId::new(id),
            region: RegionId::new(1),
            position: geography::GlobalPosition { x: 3, y: 4 },
            traits: biology::Traits::new(
                0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 50_000.0, 0.5,
            ),
            biology: biology::BiologicalState::founder(biology::Sex::Female),
            genealogy: None,
            brain: brain_api::BrainSnapshot {
                architecture: brain_api::BrainArchitecture::Random,
                payload: Vec::new(),
            },
            associative_memory: memory::AssociativeMemory::new(
                memory::AssociativeMemoryConfig::default(),
            ),
            spatial_memory: memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            held_object: None,
        }
    }

    /// A founder's exact [`BiologicalStateV1`] field values — same
    /// baseline `biology::BiologicalState::founder` produces, hand-spelled
    /// out field-by-field since `BiologicalStateV1` has no `founder`
    /// constructor of its own (it only exists as a frozen decode
    /// target, never constructed by real production code).
    fn sample_biological_state_v1() -> BiologicalStateV1 {
        BiologicalStateV1 {
            age_ticks: 0.0,
            sex: biology::Sex::Female,
            health: 1.0,
            hunger: 0.0,
            thirst: 0.0,
            energy: 1.0,
            temperature: 0.5,
            pain: 0.0,
            pleasure: 0.0,
            pregnant: false,
            alive: true,
            carried_resources: 0.0,
        }
    }

    /// [`IndividualRecordV2`]'s equivalent of [`sample_individual`] —
    /// same values, but with the pre-`energy_capacity` `biology` shape,
    /// for tests that need a genuinely old-generation fixture.
    fn sample_individual_v2(id: u64) -> IndividualRecordV2 {
        IndividualRecordV2 {
            id: IndividualId::new(id),
            region: RegionId::new(1),
            position: geography::GlobalPosition { x: 3, y: 4 },
            traits: biology::Traits::new(
                0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 50_000.0, 0.5,
            ),
            biology: sample_biological_state_v1(),
            genealogy: None,
            brain: brain_api::BrainSnapshot {
                architecture: brain_api::BrainArchitecture::Random,
                payload: Vec::new(),
            },
            associative_memory: memory::AssociativeMemory::new(
                memory::AssociativeMemoryConfig::default(),
            ),
            spatial_memory: memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            held_object: None,
        }
    }

    #[test]
    fn a_population_checkpoint_round_trips_through_bytes_identically() {
        let population = vec![sample_individual(1), sample_individual(2)];
        let checkpoint = Checkpoint::new_with_population(
            CheckpointId::new(1),
            WorldId::new(1),
            10,
            vec![9, 9, 9],
            population,
        );
        let bytes = checkpoint.to_bytes();
        let decoded = Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.schema_version, POPULATION_SCHEMA_VERSION);

        let original_payload = checkpoint.decode_population().unwrap();
        let decoded_payload = decoded.decode_population().unwrap();
        assert_eq!(decoded_payload.management_state, vec![9, 9, 9]);
        assert_eq!(
            decoded_payload.population.len(),
            original_payload.population.len()
        );
        assert_eq!(decoded_payload.population[0].id, IndividualId::new(1));
        assert_eq!(decoded_payload.population[1].id, IndividualId::new(2));
    }

    #[test]
    fn an_infra_only_checkpoint_created_before_this_change_still_decodes_correctly() {
        // Simulates a checkpoint written by Phase A code (schema
        // version 1, payload = raw bytes) that predates this crate
        // knowing about populations at all. `Checkpoint::new` is
        // untouched by B4.4, so this is exactly what it always produced.
        let old_checkpoint = Checkpoint::new(
            CheckpointId::new(5),
            WorldId::new(1),
            7,
            vec![1, 2, 3], // stand-in for serialized ManagementState bytes
        );
        let bytes = old_checkpoint.to_bytes();

        let decoded = Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.schema_version, INFRA_ONLY_SCHEMA_VERSION);
        assert_eq!(decoded.payload, vec![1, 2, 3]);

        // And it is correctly distinguishable from a population
        // checkpoint — decode_population must refuse it, not guess.
        assert!(matches!(
            decoded.decode_population(),
            Err(CheckpointError::NotAPopulationCheckpoint {
                found: INFRA_ONLY_SCHEMA_VERSION
            })
        ));
    }

    #[test]
    fn decode_population_on_an_infra_only_checkpoint_is_rejected_not_guessed() {
        let checkpoint = sample(); // INFRA_ONLY_SCHEMA_VERSION, arbitrary raw payload
        let result = checkpoint.decode_population();
        assert!(matches!(
            result,
            Err(CheckpointError::NotAPopulationCheckpoint { found }) if found == INFRA_ONLY_SCHEMA_VERSION
        ));
    }

    #[test]
    fn a_corrupted_population_payload_is_still_caught_by_the_outer_checksum() {
        let checkpoint = Checkpoint::new_with_population(
            CheckpointId::new(1),
            WorldId::new(1),
            10,
            vec![9, 9, 9],
            vec![sample_individual(1)],
        );
        let mut bytes = checkpoint.to_bytes();
        let flip_index = bytes.len() / 2; // somewhere inside the body, not the checksum tail
        bytes[flip_index] ^= 0xFF;
        let result = Checkpoint::from_bytes(&bytes);
        assert!(matches!(
            result,
            Err(CheckpointError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn an_empty_population_is_still_a_valid_distinct_population_checkpoint() {
        let checkpoint = Checkpoint::new_with_population(
            CheckpointId::new(1),
            WorldId::new(1),
            10,
            vec![9, 9, 9],
            Vec::new(),
        );
        let bytes = checkpoint.to_bytes();
        let decoded = Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.schema_version, POPULATION_SCHEMA_VERSION);
        let payload = decoded.decode_population().unwrap();
        assert!(payload.population.is_empty());
        assert_eq!(payload.management_state, vec![9, 9, 9]);
    }

    /// TDD proof for this task's acceptance criterion: a checkpoint
    /// carrying real chronicle data round-trips it identically.
    #[test]
    fn a_checkpoint_with_chronicle_data_round_trips_identically() {
        let mut event_log = chronicle::EventLog::new(chronicle::EventLogConfig::default());
        event_log.record(chronicle::Event::ToolAssistedHuntSucceeded {
            individual: IndividualId::new(1),
            tick: 3,
        });
        let chronicle_snapshot = RegionChronicleSnapshot {
            current_era: chronicle::Era::RegularToolUse,
            current_dynamics: chronicle::SocialDynamics {
                cooperation_rate: 0.75,
                aggression_rate: 0.25,
                resource_inequality: 0.4,
                total_interactions: 4,
            },
            population_label: chronicle::PopulationLabel::SelfChosen("S3-S7-S1".to_string()),
            event_log,
        };

        let checkpoint = Checkpoint::new_with_population_and_chronicle(
            CheckpointId::new(1),
            WorldId::new(1),
            10,
            vec![9, 9, 9],
            vec![sample_individual(1)],
            chronicle_snapshot.clone(),
        );
        let bytes = checkpoint.to_bytes();
        let decoded = Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.schema_version, POPULATION_SCHEMA_VERSION);
        let payload = decoded.decode_population().unwrap();

        assert_eq!(payload.chronicle.current_era, chronicle_snapshot.current_era);
        assert_eq!(
            payload.chronicle.current_dynamics,
            chronicle_snapshot.current_dynamics
        );
        assert_eq!(
            payload.chronicle.population_label,
            chronicle_snapshot.population_label
        );
        assert_eq!(
            payload.chronicle.event_log.events(),
            chronicle_snapshot.event_log.events()
        );
    }

    /// Backward-compatibility proof: a `POPULATION_SCHEMA_VERSION`
    /// checkpoint written by code that predates the `chronicle` field
    /// entirely (the exact [`RegionalPayloadV2`] shape, pre-dating this
    /// task) must still decode today, with `chronicle` defaulting to
    /// [`RegionChronicleSnapshot::empty`] rather than erroring or
    /// misreading trailing bytes as this field. Reuses the production
    /// `RegionalPayloadV2` shim directly (not a test-local lookalike),
    /// same discipline as the held-object compat test below.
    #[test]
    fn a_pre_chronicle_population_checkpoint_still_decodes_with_an_empty_chronicle_snapshot() {
        let old_payload = RegionalPayloadV2 {
            management_state: vec![5, 5, 5],
            population: vec![sample_individual_v2(9)],
        };
        let old_payload_bytes =
            postcard::to_allocvec(&old_payload).expect("old-shape payload always serializes");

        let old_checkpoint = Checkpoint {
            schema_version: POPULATION_SCHEMA_VERSION,
            checkpoint_id: CheckpointId::new(2),
            world_id: WorldId::new(1),
            captured_tick: 6,
            payload: old_payload_bytes,
        };
        let bytes = old_checkpoint.to_bytes();

        let decoded = Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.schema_version, POPULATION_SCHEMA_VERSION);
        let payload = decoded
            .decode_population()
            .expect("a pre-chronicle checkpoint must still decode cleanly, not error");
        assert_eq!(payload.management_state, vec![5, 5, 5]);
        assert_eq!(payload.population.len(), 1);
        assert_eq!(payload.population[0].id, IndividualId::new(9));
        let expected = RegionChronicleSnapshot::empty(RegionId::new(1));
        assert_eq!(
            payload.chronicle.current_era, expected.current_era,
            "a checkpoint written before the chronicle field existed must default its era, \
             not error and not misread trailing bytes as this field"
        );
        assert_eq!(payload.chronicle.current_dynamics, expected.current_dynamics);
        assert_eq!(
            payload.chronicle.population_label, expected.population_label,
            "the default label must derive its RegionId from the pre-chronicle population's \
             own real region (here, region 1), not an arbitrary placeholder"
        );
        assert!(payload.chronicle.event_log.is_empty());
    }

    #[test]
    fn a_pre_held_object_population_checkpoint_still_decodes_with_a_none_held_object() {
        // Regression/compat proof for Task D1.2's additive field: a
        // POPULATION_SCHEMA_VERSION checkpoint written by code that
        // predates `held_object` entirely (no schema version bump, per
        // docs/mechanics/checkpoint-population.md's documented
        // extension path) must still decode today — with `held_object`
        // defaulting to `None` via `decode_population`'s
        // `RegionalPayloadV1` fallback, not an error and not silently
        // misreading subsequent bytes as if they belonged to this
        // field. Reuses the *production* `IndividualRecordV1`/
        // `RegionalPayloadV1` shim types directly (rather than a
        // test-local duplicate) so this test exercises the exact same
        // fallback shape `decode_population` actually falls back to,
        // not a lookalike that could silently drift from it.
        let old_record = IndividualRecordV1 {
            id: IndividualId::new(3),
            region: RegionId::new(1),
            position: geography::GlobalPosition { x: 1, y: 2 },
            traits: biology::Traits::new(
                0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 50_000.0, 0.5,
            ),
            biology: sample_biological_state_v1(),
            genealogy: None,
            brain: brain_api::BrainSnapshot {
                architecture: brain_api::BrainArchitecture::Random,
                payload: Vec::new(),
            },
            associative_memory: memory::AssociativeMemory::new(
                memory::AssociativeMemoryConfig::default(),
            ),
            spatial_memory: memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
        };
        let old_payload = RegionalPayloadV1 {
            management_state: vec![7, 7, 7],
            population: vec![old_record],
        };
        let old_payload_bytes =
            postcard::to_allocvec(&old_payload).expect("old-shape payload always serializes");

        // Hand-build the `Checkpoint` envelope the same way
        // `Checkpoint::new_with_population` would have, but with the
        // genuinely old-shape payload bytes in place of today's
        // `RegionalPayload` encoding.
        let old_checkpoint = Checkpoint {
            schema_version: POPULATION_SCHEMA_VERSION,
            checkpoint_id: CheckpointId::new(1),
            world_id: WorldId::new(1),
            captured_tick: 5,
            payload: old_payload_bytes,
        };
        let bytes = old_checkpoint.to_bytes();

        let decoded = Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.schema_version, POPULATION_SCHEMA_VERSION);
        let payload = decoded
            .decode_population()
            .expect("a pre-held_object checkpoint must still decode cleanly, not error");
        assert_eq!(payload.management_state, vec![7, 7, 7]);
        assert_eq!(payload.population.len(), 1);
        assert_eq!(payload.population[0].id, IndividualId::new(3));
        assert_eq!(
            payload.population[0].held_object, None,
            "a checkpoint written before held_object existed must default it to None, \
             not error and not misread trailing bytes as this field"
        );
    }

    /// SPEC-energy-and-nutrition.md's E1.1 backward-compatibility proof,
    /// the direct analogue of
    /// `a_pre_held_object_population_checkpoint_still_decodes_with_a_none_held_object`
    /// one field deeper: a `POPULATION_SCHEMA_VERSION` checkpoint
    /// written by code that already has `held_object` and the
    /// `chronicle` field (i.e. the real
    /// [`RegionalPayloadV3`]/[`IndividualRecordV2`] shape — see those
    /// types' own doc comments for why this, not
    /// `RegionalPayloadV1`/`RegionalPayloadV2`, is the realistic
    /// "actual old checkpoint on disk" shape) but predates
    /// `energy_capacity` entirely must still decode today, with
    /// `energy_capacity` defaulting to `1.0` (a full ceiling — the
    /// honest reading of "never subject to capacity depletion," per
    /// `BiologicalStateV1`'s own doc comment) rather than erroring or
    /// misreading trailing bytes as this field. Reuses the *production*
    /// shim types directly, same discipline as this file's other
    /// backward-compatibility tests.
    #[test]
    fn a_pre_energy_capacity_population_checkpoint_still_decodes_with_a_full_energy_capacity() {
        let old_payload = RegionalPayloadV3 {
            management_state: vec![4, 4, 4],
            population: vec![sample_individual_v2(11)],
            chronicle: RegionChronicleSnapshot::empty(RegionId::new(1)),
        };
        let old_payload_bytes =
            postcard::to_allocvec(&old_payload).expect("old-shape payload always serializes");

        let old_checkpoint = Checkpoint {
            schema_version: POPULATION_SCHEMA_VERSION,
            checkpoint_id: CheckpointId::new(3),
            world_id: WorldId::new(1),
            captured_tick: 7,
            payload: old_payload_bytes,
        };
        let bytes = old_checkpoint.to_bytes();

        let decoded = Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.schema_version, POPULATION_SCHEMA_VERSION);
        let payload = decoded
            .decode_population()
            .expect("a pre-energy_capacity checkpoint must still decode cleanly, not error");
        assert_eq!(payload.management_state, vec![4, 4, 4]);
        assert_eq!(payload.population.len(), 1);
        assert_eq!(payload.population[0].id, IndividualId::new(11));
        assert_eq!(
            payload.population[0].biology.energy_capacity(),
            1.0,
            "a checkpoint written before energy_capacity existed must default it to a full \
             ceiling, not error and not misread trailing bytes as this field"
        );
        assert_eq!(payload.population[0].biology.health(), 1.0);
    }

    /// The literal B4.4 acceptance criterion: "a full population
    /// (biology+brain+genome+memory) round-trips through checkpoint/
    /// restore identically." Unlike the other tests above, this one
    /// uses a genuinely *trained* `TabularBrain` (not an empty/default
    /// one) and populated memory, and checks restored *behavior*
    /// (`q_value` for a trained state), not just that bytes exist.
    #[test]
    fn checkpoint_population_round_trip_preserves_a_full_individual_with_a_trained_brain_and_memory(
    ) {
        use brain_api::Brain;

        // Train a real brain on a few experiences — not the empty
        // default every other test in this file uses.
        let mut brain = brain_tabular::TabularBrain::with_defaults(42);
        let action = brain_api::ALL_ACTIONS[0];
        for i in 0..5 {
            let mut internal = [0.0; senses::INTERNAL_LEN];
            internal[0] = i as f32 * 0.1;
            let obs = senses::Observation::new(
                internal,
                [0.0; senses::VISUAL_LEN],
                [0.0; senses::AUDITORY_LEN],
                [0.0; senses::TACTILE_LEN],
                [0.0; senses::SMELL_LEN],
            );
            brain.learn(&brain_api::Experience {
                observation: obs,
                action: motor::ActionIntent { kind: action },
                reward: i as f32,
                next_observation: obs,
                next_action: None,
                terminal: true,
            });
        }
        let brain_snapshot = brain.snapshot();

        let mut associative =
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default());
        associative.observe([1.0; 8], 0.5, 10);
        let mut spatial = memory::SpatialMemory::new(memory::SpatialMemoryConfig::default());
        spatial.remember((3, 4), 0.7, 11);

        let individual = IndividualRecord {
            id: IndividualId::new(7),
            region: RegionId::new(2),
            position: geography::GlobalPosition { x: 17, y: 9 },
            traits: biology::Traits::new(
                0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 60_000.0, 0.6,
            ),
            biology: biology::BiologicalState::founder(biology::Sex::Male),
            genealogy: Some(reproduction::Genealogy {
                individual: IndividualId::new(7),
                parent_a: IndividualId::new(1),
                parent_b: IndividualId::new(2),
                generation: 1,
            }),
            brain: brain_snapshot,
            associative_memory: associative,
            spatial_memory: spatial,
            held_object: Some(
                materials::MaterialProperties::new(1.2, 0.8, 0.6, 0.9, -0.1, 0.7).unwrap(),
            ),
        };

        let checkpoint = Checkpoint::new_with_population(
            CheckpointId::new(1),
            WorldId::new(1),
            100,
            vec![42, 42],
            vec![individual],
        );

        // The full round trip: to_bytes (checksum included) -> from_bytes
        // -> decode_population, exactly the path a real restart/restore
        // would take.
        let bytes = checkpoint.to_bytes();
        let decoded_checkpoint = Checkpoint::from_bytes(&bytes).unwrap();
        let restored = decoded_checkpoint.decode_population().unwrap();

        assert_eq!(restored.population.len(), 1);
        let restored_individual = &restored.population[0];
        assert_eq!(restored_individual.id, IndividualId::new(7));
        assert_eq!(restored_individual.region, RegionId::new(2));
        assert_eq!(
            restored_individual.position,
            geography::GlobalPosition { x: 17, y: 9 }
        );
        assert_eq!(
            restored_individual.genealogy,
            Some(reproduction::Genealogy {
                individual: IndividualId::new(7),
                parent_a: IndividualId::new(1),
                parent_b: IndividualId::new(2),
                generation: 1,
            })
        );
        assert_eq!(restored_individual.biology.health(), 1.0);

        // Behavioral proof, not just byte presence: reconstruct a real
        // brain from the restored snapshot and confirm it learned the
        // same thing the original did.
        let restored_brain = brain_tabular::TabularBrain::from_snapshot(
            &restored_individual.brain,
            999,
            brain_tabular::TabularConfig::default(),
        )
        .unwrap();
        for i in 0..5 {
            let mut internal = [0.0; senses::INTERNAL_LEN];
            internal[0] = i as f32 * 0.1;
            let obs = senses::Observation::new(
                internal,
                [0.0; senses::VISUAL_LEN],
                [0.0; senses::AUDITORY_LEN],
                [0.0; senses::TACTILE_LEN],
                [0.0; senses::SMELL_LEN],
            );
            assert_eq!(
                restored_brain.q_value(&obs, action),
                brain.q_value(&obs, action),
                "restored brain's learned Q-value for entry {i} must match the original exactly"
            );
        }

        // Memory, too: restored predictions/recall must match.
        assert_eq!(
            restored_individual.associative_memory.predict(&[1.0; 8]),
            Some(0.5)
        );
        assert_eq!(restored_individual.spatial_memory.recall((3, 4)), Some(0.7));

        // The held-object slot (Task D1.2) round-trips exactly too.
        assert_eq!(
            restored_individual.held_object,
            Some(materials::MaterialProperties::new(1.2, 0.8, 0.6, 0.9, -0.1, 0.7).unwrap())
        );

        // And the genome is recoverable from the restored phenotype —
        // the documented reason a separate genome field isn't stored.
        let recovered_genome = genome::Genome::from_traits(&restored_individual.traits);
        assert_eq!(
            recovered_genome,
            genome::Genome::from_traits(&individual_traits_for_comparison())
        );
    }

    fn individual_traits_for_comparison() -> biology::Traits {
        biology::Traits::new(0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 60_000.0, 0.6)
    }
}
