//! The engine: a lane holds a stream of batches rather than one resident table.
//!
//! Nine components, each of which is its own `mod.rs` and nothing else. `plan` is the vocabulary —
//! the nodes, the layout and schema they declare, the rules a tree has to satisfy — and how a tree
//! is wired over them. `wire` is what crosses to the C++ side. `planner` builds a plan,
//! `optimizer` rewrites it while it is built, `executor` runs one, and `plan_text` renders any of
//! it. `common` is the row-byte formula all four price by. `stats` counts a dataset's distinct
//! values into its sidecar and reads them back, with the footers' ranges, for the planner.
//! `test_support` is the harness's and exists only behind its feature, as does `prototypes`, code
//! that measures an idea and that no engine module may name. The reasons behind each shape are in
//! `llm-wiki/architecture.md`.

// Bare `pub` claims the CLI calls the item; the lint holds the claim once the components'
// items are `pub(crate)` (`coding-style.md`, Visibility).
#![warn(unreachable_pub)]

#[cfg(all(feature = "gpu", feature = "rust-only"))]
compile_error!("gpu needs the FFI linked; rust-only removes it. Pass one or neither.");

pub mod common;
pub mod executor;
pub mod optimizer;
pub mod plan;
pub mod plan_text;
pub mod planner;
#[cfg(feature = "test-support")]
pub mod prototypes;
pub mod stats;
#[cfg(feature = "test-support")]
pub mod test_support;
#[cfg(test)]
mod tests;
pub mod wire;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use datafusion::datasource::file_format::parquet::ParquetFormat;
use datafusion::datasource::listing::{
    ListingOptions, ListingTable, ListingTableConfig, ListingTableUrl,
};
use datafusion::error::Result;
use datafusion::execution::SessionStateBuilder;
use datafusion::execution::context::SessionContext;
use datafusion::optimizer::Optimizer;
use datafusion::physical_optimizer::optimizer::PhysicalOptimizer;

pub fn build_session_state(target_partitions: usize) -> SessionContext {
    let base = SessionContext::new();
    let mut config = base
        .state()
        .config()
        .clone()
        .with_option_extension(executor::PeacockOptions::default());
    config.options_mut().execution.target_partitions = target_partitions;
    // The registration door read_table does not take: DataFusion's own register_parquet
    // builds its format from this config alone (#183, archive/archived-tasks.md, utf8-everywhere).
    config
        .options_mut()
        .execution
        .parquet
        .schema_force_view_types = false;
    // `NOT IN` is wrong in DataFusion 45 wherever a key can be NULL, and the rewrite has to
    // run before the subquery is decorrelated into a join (#80, join-rewrite-design.md §3.5).
    let mut rules = Optimizer::new().rules;
    let at = rules
        .iter()
        .position(|rule| rule.name() == "decorrelate_predicate_subquery")
        .expect("DataFusion 45 has decorrelate_predicate_subquery");
    rules.insert(at, Arc::new(planner::NullAwareNotIn));
    // A sort pushed below a join cuts the probe at its fetch before the join matches it, and a
    // device join keeps no order (#322); the barrier has to stand before the pushdown runs.
    let mut physical = PhysicalOptimizer::new().rules;
    let at = physical
        .iter()
        .position(|rule| rule.name() == "EnforceSorting")
        .expect("DataFusion 45 has EnforceSorting");
    physical.insert(at, Arc::new(planner::JoinSortBarrier));
    let state = SessionStateBuilder::new_from_existing(base.state())
        .with_config(config)
        .with_optimizer_rules(rules)
        .with_physical_optimizer_rules(physical)
        .build();

    SessionContext::new_with_state(state)
}

async fn read_table(
    path: PathBuf,
    ctx: &SessionContext,
) -> Result<(String, Arc<ListingTable>), ()> {
    if path.extension().and_then(|e| e.to_str()) != Some("parquet") {
        ()
    }

    let table_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| {
            datafusion::error::DataFusionError::Plan(format!(
                "could not derive table name from path: {}",
                path.display()
            ))
        })
        .unwrap()
        .to_string();

    let table_url = ListingTableUrl::parse(path.to_str().unwrap()).unwrap();
    // Strings are Utf8 from the leaf up: in DataFusion 45 the parquet reader is what puts
    // a view type into a plan, and cuDF has no view layout (#183, archive/archived-tasks.md, utf8-everywhere).
    // This format's own options are what infer_schema reads; the session config is not,
    // and register_parquet reads the session config alone, so build_session_state sets it too.
    let format = Arc::new(planner::NullCountParquet(
        ParquetFormat::default()
            .with_enable_pruning(true)
            .with_force_view_types(false),
    ));
    let listing_options = ListingOptions::new(format).with_file_extension(".parquet");

    let resolved_schema = listing_options
        .infer_schema(&ctx.state(), &table_url)
        .await
        .unwrap();

    let config = ListingTableConfig::new(table_url)
        .with_listing_options(listing_options)
        .with_schema(resolved_schema);

    let table = Arc::new(ListingTable::try_new(config).unwrap());

    Ok((table_name, table))
}

pub async fn register_tables_for(ctx: SessionContext, data_dir: &Path) -> Result<SessionContext> {
    for entry in std::fs::read_dir(data_dir)? {
        let path = entry?.path();
        let Ok((table_name, table)) = read_table(path, &ctx).await else {
            continue;
        };
        ctx.register_table(&table_name, table)?;
    }

    Ok(ctx)
}
