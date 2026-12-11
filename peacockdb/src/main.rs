//! The CLI: plan a query and run it on the CPU backend, or count a dataset's statistics.
//!
//! CPU only, and not because the GPU path is unreachable from here — it is the same tree,
//! a turbofish away. It is that most queries the corpus covers are still refused on a
//! device (the gpu cells of testdata/cost-registry.csv), so a `--gpu` flag would fail on nearly every
//! input it was given. It becomes worth adding when that stops being true.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use datafusion::arrow::util::pretty::print_batches;
use peacockdb_core::executor::CpuBackend;
use peacockdb_core::executor::run;
use peacockdb_core::planner;
use peacockdb_core::planner::{BatchSizing, PlanKnobs, SMALL_TABLE_BYTES};
use peacockdb_core::stats::{self, Method};
use peacockdb_core::{build_session_state, register_tables_for};

#[derive(Parser)]
#[command(
    name = "peacockdb",
    about = "Run one SQL query over a directory of Parquet",
    subcommand_negates_reqs = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Directory of Parquet files; each file becomes a table named after its stem.
    #[arg(long, required = true)]
    data_dir: Option<PathBuf>,

    /// SQL query to execute.
    #[arg(long, required = true)]
    query: Option<String>,

    /// Lanes to plan for (defaults to number of CPUs).
    #[arg(long)]
    target_partitions: Option<usize>,

    /// Memory budget in bytes the batch sizes are derived from (defaults to 2 GiB).
    #[arg(long, default_value_t = 2 * 1024 * 1024 * 1024)]
    memory_budget: u64,
}

#[derive(Subcommand)]
enum Command {
    /// Count every table of a dataset directory into its statistics sidecar, and sample its
    /// string columns into `<dir name>.samples` beside it.
    Analyze {
        /// The dataset directory, `<bench>.sf<N>`.
        dir: PathBuf,

        /// Count exactly into `<dir>/../stats/<dir name>.json`; without it HyperLogLog counts past
        /// 65,536 values, into `<dir name>.hll.json`.
        #[arg(long)]
        exact: bool,

        /// The sidecar to write instead.
        #[arg(long)]
        out: Option<PathBuf>,

        /// The composite list; by default `<dir>/../stats/<bench>.composites` where it exists.
        #[arg(long)]
        composites: Option<PathBuf>,

        /// A decision log whose `asked` sets are inserted into the composite list and counted.
        #[arg(long, requires = "composites")]
        asked: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if let Some(Command::Analyze {
        dir,
        exact,
        out,
        composites,
        asked,
    }) = cli.command
    {
        let method = if exact {
            Method::Exact
        } else {
            Method::Estimated
        };
        let (out, composites, asked) = (out.as_deref(), composites.as_deref(), asked.as_deref());
        let written = stats::analyze(&dir, method, out, composites, asked)
            .map_err(|why| anyhow::anyhow!("{why}"))?;
        println!("{written}");
        return Ok(());
    }
    let (Some(data_dir), Some(query)) = (cli.data_dir, cli.query) else {
        unreachable!("clap requires both where no subcommand is given");
    };

    let target_partitions = cli.target_partitions.unwrap_or_else(num_cpus::get);
    let ctx = register_tables_for(build_session_state(target_partitions), &data_dir).await?;
    let plan = ctx.sql(&query).await?.create_physical_plan().await?;
    let knobs = PlanKnobs {
        target_partitions,
        sizing: BatchSizing::Budgeted,
        budget: cli.memory_budget,
        small_table_bytes: SMALL_TABLE_BYTES,
    };
    let (tree, _memory) = planner::plan(&plan, knobs)
        .map_err(|why| anyhow::anyhow!("this query cannot be planned: {why}"))?;
    let report = run::<CpuBackend>(tree.as_ref(), &ctx.task_ctx(), None)
        .map_err(|why| anyhow::anyhow!("{why}"))?;

    let batches: Vec<_> = report
        .batches
        .iter()
        .map(|batch| batch.record_batch().clone())
        .collect();
    print_batches(&batches)?;

    Ok(())
}
