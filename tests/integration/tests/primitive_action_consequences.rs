//! Demonstrates the real, deterministic consequence each new primitive
//! action (`Strike`, `Manipulate`, `PhysicalInteraction`) triggers when
//! a tick loop wires it up — mirroring the existing pattern where
//! `motor` only names the intent and a tick loop with access to the
//! owning crate (`social`, `materials`, `reproduction`) decides the
//! actual physical consequence (see `motor::ActionKind::Ingest`'s
//! relationship to `ecology::ForagingGrid` for the established
//! precedent). This is a demonstration of the pattern, not a rewiring
//! of every existing tick loop — see
//! `docs/mechanics/motor-strike-manipulate-interaction.md`.

use biology::{BiologicalState, Sex};
use motor::{ActionIntent, ActionKind, Direction};
use reproduction::{can_conceive, FertilityConfig};
use social::inflict_injury;

/// A tick loop deciding whether `Strike` has a target: here, simply
/// "is there a living individual adjacent in the struck direction."
/// Real geography-aware adjacency would come from `geography`/`motor`'s
/// position types; this stays position-agnostic to isolate the
/// consequence-wiring itself.
fn apply_strike(intent: ActionIntent, target: Option<&mut BiologicalState>, damage: f32) {
    if let ActionKind::Strike(_direction) = intent.kind {
        if let Some(victim) = target {
            let _ = inflict_injury(victim, damage);
        }
    }
}

#[test]
fn striking_an_adjacent_target_actually_reduces_its_health() {
    let mut victim = BiologicalState::founder(Sex::Female);
    let intent = ActionIntent {
        kind: ActionKind::Strike(Direction::North),
    };
    apply_strike(intent, Some(&mut victim), 0.3);
    assert_eq!(
        victim.health(),
        0.7,
        "a real Strike with a real target must actually invoke inflict_injury, \
         not just be a labelled no-op"
    );
}

#[test]
fn striking_with_no_target_present_leaves_nothing_to_affect() {
    // Negative case: the tick loop has nothing to strike, so nothing
    // happens. There is no implicit "strike whatever is nearest."
    let intent = ActionIntent {
        kind: ActionKind::Strike(Direction::East),
    };
    apply_strike(intent, None, 0.5);
    // No panic, no side effect to assert against — absence of a
    // target is handled, not a crash.
}

#[test]
fn a_non_strike_action_never_invokes_inflict_injury_even_with_a_target_present() {
    let mut bystander = BiologicalState::founder(Sex::Male);
    let intent = ActionIntent {
        kind: ActionKind::Rest,
    };
    apply_strike(intent, Some(&mut bystander), 0.9);
    assert_eq!(
        bystander.health(),
        1.0,
        "only a real Strike intent may trigger injury"
    );
}

/// A tick loop deciding whether `Manipulate` has valid materials to
/// act on: here, two carried materials get combined when present.
fn apply_manipulate(
    intent: ActionIntent,
    carried: Option<(materials::MaterialProperties, materials::MaterialProperties)>,
) -> Option<materials::MaterialProperties> {
    if intent.kind != ActionKind::Manipulate {
        return None;
    }
    carried.map(|(a, b)| materials::combine(a, b))
}

#[test]
fn manipulating_two_carried_materials_actually_combines_them() {
    let stone =
        materials::MaterialProperties::new(2.0, 1.0, 0.9, 0.1, 0.0, 0.9).expect("valid stone");
    let flint =
        materials::MaterialProperties::new(0.5, 0.3, 0.8, 0.9, 0.0, 0.8).expect("valid flint");
    let intent = ActionIntent {
        kind: ActionKind::Manipulate,
    };
    let result = apply_manipulate(intent, Some((stone, flint)))
        .expect("Manipulate with real materials present must produce a combined result");
    assert_eq!(
        result.mass,
        stone.mass + flint.mass,
        "mass must be conserved"
    );
    assert_eq!(
        result.sharpness,
        flint.sharpness.max(stone.sharpness),
        "combination takes the sharper constituent, same rule as materials::combine"
    );
}

#[test]
fn manipulating_with_nothing_to_combine_produces_no_result() {
    let intent = ActionIntent {
        kind: ActionKind::Manipulate,
    };
    assert_eq!(apply_manipulate(intent, None), None);
}

#[test]
fn a_non_manipulate_action_never_combines_materials_even_with_some_carried() {
    let a = materials::MaterialProperties::new(1.0, 1.0, 0.5, 0.5, 0.5, 0.5).unwrap();
    let b = materials::MaterialProperties::new(1.0, 1.0, 0.5, 0.5, 0.5, 0.5).unwrap();
    let intent = ActionIntent {
        kind: ActionKind::Grasp,
    };
    assert_eq!(apply_manipulate(intent, Some((a, b))), None);
}

/// A comfortably-above-`FertilityConfig::default().min_reproductive_age_ticks`
/// age, so these tests exercise the `PhysicalInteraction`-gating logic
/// they're actually about, not `reproduction`'s separate maturity gate.
const ADULT_AGE: f32 = 1_000_000.0;

/// A tick loop deciding whether reproduction may be *attempted*: per
/// this project's "no high-level commands" rule, reproduction is not a
/// `Mate` action a brain can directly invoke. Instead, `PhysicalInteraction`
/// is the behavioral precondition — conception is only even considered
/// when *both* individuals chose it in the same tick while adjacent;
/// `reproduction::can_conceive`'s existing pure biological gate (dead/
/// pregnant/fertility-threshold checks) still applies on top.
fn attempt_conception(
    mother_action: ActionKind,
    father_action: ActionKind,
    mother: &BiologicalState,
    mother_fertility: f32,
    father: &BiologicalState,
    father_fertility: f32,
    config: &FertilityConfig,
) -> bool {
    if mother_action != ActionKind::PhysicalInteraction
        || father_action != ActionKind::PhysicalInteraction
    {
        return false;
    }
    can_conceive(
        mother.is_alive(),
        mother.is_pregnant(),
        mother_fertility,
        mother.age_ticks(),
        father.is_alive(),
        father_fertility,
        father.age_ticks(),
        config,
    )
    .is_ok()
}

#[test]
fn conception_is_only_attempted_when_both_parents_chose_physical_interaction() {
    let mother = BiologicalState::founder_with_age(Sex::Female, ADULT_AGE);
    let father = BiologicalState::founder_with_age(Sex::Male, ADULT_AGE);
    let config = FertilityConfig::default();

    assert!(
        attempt_conception(
            ActionKind::PhysicalInteraction,
            ActionKind::PhysicalInteraction,
            &mother,
            1.0,
            &father,
            1.0,
            &config,
        ),
        "both choosing PhysicalInteraction, biologically eligible -> conception attempted"
    );
}

#[test]
fn conception_is_never_attempted_if_only_one_parent_chose_physical_interaction() {
    let mother = BiologicalState::founder_with_age(Sex::Female, ADULT_AGE);
    let father = BiologicalState::founder_with_age(Sex::Male, ADULT_AGE);
    let config = FertilityConfig::default();

    assert!(!attempt_conception(
        ActionKind::PhysicalInteraction,
        ActionKind::Rest, // father didn't choose it
        &mother,
        1.0,
        &father,
        1.0,
        &config,
    ));
    assert!(!attempt_conception(
        ActionKind::Rest, // mother didn't choose it
        ActionKind::PhysicalInteraction,
        &mother,
        1.0,
        &father,
        1.0,
        &config,
    ));
}

#[test]
fn choosing_physical_interaction_does_not_bypass_biological_eligibility() {
    // Both choosing the action is necessary but not sufficient — a
    // dead/already-pregnant/below-fertility-threshold pair still can't
    // conceive just because they both picked PhysicalInteraction.
    let mut mother = BiologicalState::founder_with_age(Sex::Female, ADULT_AGE);
    mother.adjust_health(-1.0).unwrap(); // kill the mother
    let father = BiologicalState::founder_with_age(Sex::Male, ADULT_AGE);
    let config = FertilityConfig::default();

    assert!(!attempt_conception(
        ActionKind::PhysicalInteraction,
        ActionKind::PhysicalInteraction,
        &mother,
        1.0,
        &father,
        1.0,
        &config,
    ));
}
