//! The scan mapping: which row groups a scan reads, and what each measures.
//!
//! Called from `Translator::source`: pruning reads the parquet statistics, and the metadata
//! pass turns what survives into row counts and bytes. `plan::partition` then cuts that into a
//! lane-major list of batches. Nothing else in the engine asks either of them, which is what
//! makes this a subcomponent rather than a peer: as a sibling of `translator` it would be the
//! design's only subcomponent-to-subcomponent edge. The metadata pass is also relayed out
//! through `planner/mod.rs` for the query-fuser prototype, which re-reads a fused scan.

mod parquet_meta;
mod rowgroup_prune;

use datafusion::datasource::physical_plan::ParquetExec;

use crate::plan::{PlanError, ScanMetadata};

/// The table a scan reads, by the name the query used.
pub(crate) fn parquet_table_name(parquet: &ParquetExec) -> Option<String> {
    parquet_meta::parquet_table_name(parquet)
}

/// The row groups pruning leaves, with the rows and projected bytes of each.
pub(crate) fn survivor_metadata(parquet: &ParquetExec) -> Result<ScanMetadata, PlanError> {
    parquet_meta::survivor_metadata(parquet)
}

/// The row groups `keep` names in the file at `path`, measured over the file ordinals
/// `projected`: what a fused scan's union is read through.
pub(crate) fn row_group_metadata(
    path: &str,
    projected: &[usize],
    keep: Option<&[u32]>,
) -> Result<ScanMetadata, PlanError> {
    parquet_meta::row_group_metadata(path, projected, keep)
}
