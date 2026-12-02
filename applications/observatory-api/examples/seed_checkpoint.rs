//! Dev/test utility only: writes a short real sequence of valid regional
//! checkpoint files to disk in the exact layout `replay::checkpoint_path`
//! expects (`{dir}/world-{world}/region-{region}/tick-{tick}.bin`), with
//! a small real population (a founder and a second-generation
//! individual with genealogy) that visibly *moves* between ticks — so
//! manual/browser-based verification of the replay UI's terrain +
//! individual-position rendering has something real to render, without
//! needing a full running simulation. No experiment in this project
//! currently writes checkpoints carrying individual position during a
//! normal run (position was only just added to `IndividualRecord`), so
//! this seeding tool remains the established way to produce real replay
//! fixtures, per the pattern already used by earlier W4/W5 rounds.
//!
//! Usage: `cargo run -p observatory-api --example seed_checkpoint -- <dir> <world_id> <region_id> <start_tick> [tick_count]`
//! `tick_count` defaults to 1 (single static checkpoint, original
//! behavior); pass e.g. 5 to get a walkable sequence of moving ticks.

use brain_api::Brain;
use identifiers::{CheckpointId, IndividualId, RegionId, WorldId};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 5 || args.len() > 6 {
        eprintln!("usage: seed_checkpoint <dir> <world_id> <region_id> <start_tick> [tick_count]");
        std::process::exit(1);
    }
    let dir = &args[1];
    let world_id: u64 = args[2].parse().expect("world_id must be a u64");
    let region_id: u64 = args[3].parse().expect("region_id must be a u64");
    let start_tick: u64 = args[4].parse().expect("start_tick must be a u64");
    let tick_count: u64 = args
        .get(5)
        .map(|s| s.parse().expect("tick_count must be a u64"))
        .unwrap_or(1);

    let origin = geography::region_origin(RegionId::new(region_id));

    for step in 0..tick_count {
        let tick = start_tick + step;

        // Two individuals walking a simple diagonal path across the
        // region, so consecutive ticks show real, distinct positions —
        // the "ant farm" movement effect the replay UI needs to render.
        let founder = persistence::IndividualRecord {
            id: IndividualId::new(1),
            region: RegionId::new(region_id),
            position: geography::GlobalPosition {
                x: origin.x + 10 + step as i64,
                y: origin.y + 10 + step as i64,
            },
            traits: biology::Traits::new(
                0.6, 0.5, 0.5, 0.7, 0.4, 0.3, 0.6, 0.4, 0.6, 15_000.0, 0.5,
            ),
            biology: biology::BiologicalState::founder(biology::Sex::Female),
            genealogy: None,
            brain: brain_tabular::TabularBrain::new(0, Default::default()).snapshot(),
            associative_memory: memory::AssociativeMemory::new(Default::default()),
            spatial_memory: memory::SpatialMemory::new(Default::default()),
            held_object: None,
        };

        let mut descendant = persistence::IndividualRecord {
            id: IndividualId::new(2),
            region: RegionId::new(region_id),
            position: geography::GlobalPosition {
                x: origin.x + 40 - step as i64,
                y: origin.y + 20 + step as i64,
            },
            traits: biology::Traits::new(
                0.5, 0.6, 0.4, 0.5, 0.6, 0.2, 0.7, 0.3, 0.5, 14_500.0, 0.6,
            ),
            biology: biology::BiologicalState::founder(biology::Sex::Male),
            genealogy: None,
            brain: brain_linear::LinearBrain::new(0, Default::default()).snapshot(),
            associative_memory: memory::AssociativeMemory::new(Default::default()),
            spatial_memory: memory::SpatialMemory::new(Default::default()),
            held_object: None,
        };
        descendant.genealogy = Some(reproduction::Genealogy {
            individual: IndividualId::new(2),
            parent_a: IndividualId::new(1),
            parent_b: IndividualId::new(1),
            generation: 1,
        });

        let checkpoint = persistence::Checkpoint::new_with_population(
            CheckpointId::new(1 + step),
            WorldId::new(world_id),
            tick,
            vec![1, 2, 3],
            vec![founder, descendant],
        );

        let region_dir = std::path::Path::new(dir)
            .join(format!("world-{world_id}"))
            .join(format!("region-{region_id}"));
        std::fs::create_dir_all(&region_dir).expect("failed to create checkpoint directory");
        let path = region_dir.join(format!("tick-{tick}.bin"));
        std::fs::write(&path, checkpoint.to_bytes()).expect("failed to write checkpoint");
        println!("wrote real checkpoint to {}", path.display());
    }
}
