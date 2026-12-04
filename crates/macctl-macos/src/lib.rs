//! Native metadata inspection and legacy preview validation. Mutation lives in the executor and providers.
mod scan;
mod system;
pub use scan::{identity, scan, scan_controlled, validate_plan};
pub use system::system_info;
