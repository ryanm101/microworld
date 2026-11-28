//! Dev/test utility only: writes one real, valid regional checkpoint
//! file to disk in the exact layout `replay::checkpoint_path` expects
//! (`{dir}/world-{world}/region-{region}/tick-{tick}.bin`), with a
//! small real population (a founder and a second-generation
//! individual with genealogy) — so manual/browser-based verification
//! of the replay UI has something real to render, without needing a
//! full running simulation.
//!
//! Usage: `cargo run -p observatory-api --example seed_checkpoint -- <dir> <world_id> <region_id> <tick>`

use brain_api::Brain;
use identifiers::{CheckpointId, IndividualId, RegionId, WorldId};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, dir, world_id, region_id, tick] = args.as_slice() else {
        eprintln!("usage: seed_checkpoint <dir> <world_id> <region_id> <tick>");
        std::process::exit(1);
    };
    let world_id: u64 = world_id.parse().expect("world_id must be a u64");
    let region_id: u64 = region_id.parse().expect("region_id must be a u64");
    let tick: u64 = tick.parse().expect("tick must be a u64");

    let founder = persistence::IndividualRecord {
        id: IndividualId::new(1),
        region: RegionId::new(region_id),
        traits: biology::Traits::new(0.6, 0.5, 0.5, 0.7, 0.4, 0.3, 0.6, 0.4, 0.6, 15_000.0, 0.5),
        biology: biology::BiologicalState::founder(biology::Sex::Female),
        genealogy: None,
        brain: brain_tabular::TabularBrain::new(0, Default::default()).snapshot(),
        associative_memory: memory::AssociativeMemory::new(Default::default()),
        spatial_memory: memory::SpatialMemory::new(Default::default()),
    };

    let mut descendant = persistence::IndividualRecord {
        id: IndividualId::new(2),
        region: RegionId::new(region_id),
        traits: biology::Traits::new(0.5, 0.6, 0.4, 0.5, 0.6, 0.2, 0.7, 0.3, 0.5, 14_500.0, 0.6),
        biology: biology::BiologicalState::founder(biology::Sex::Male),
        genealogy: None,
        brain: brain_linear::LinearBrain::new(0, Default::default()).snapshot(),
        associative_memory: memory::AssociativeMemory::new(Default::default()),
        spatial_memory: memory::SpatialMemory::new(Default::default()),
    };
    descendant.genealogy = Some(reproduction::Genealogy {
        individual: IndividualId::new(2),
        parent_a: IndividualId::new(1),
        parent_b: IndividualId::new(1),
        generation: 1,
    });

    let checkpoint = persistence::Checkpoint::new_with_population(
        CheckpointId::new(1),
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
