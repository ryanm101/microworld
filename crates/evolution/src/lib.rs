//! Cognitive evolution: structural mutation (SPEC-cognitive-evolution.md
//! §24.4) operating on `brain_genome::BrainGenome`. Cognitive energy
//! cost (§24.8) and lifetime architecture conversion are separate
//! concerns tracked in `crates/biology` and `crates/brain/*`
//! respectively — see `docs/mechanics/evolution-mutation.md`.

pub mod lifetime_conversion;
pub mod structural_mutation;
