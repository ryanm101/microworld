pub mod interactions;
pub mod processing;
pub mod properties;

pub use interactions::{combine, separate, InteractionError};
pub use processing::{apply_effort_multiplier, effort_multiplier, ProcessingEffortConfig};
pub use properties::{MaterialProperties, MaterialPropertiesError};
