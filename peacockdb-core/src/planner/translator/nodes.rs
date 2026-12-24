//! One arm per DataFusion node kind: what this engine's tree carries in its place.
//!
//! A conscious decision per kind — nothing is carried over implicitly, and an unrecognized
//! node is a plan-time error naming it. What is reused is DataFusion's planning: the
//! coercions, the decimal scales, the per-aggregate state schemas. What is not is its
//! execution semantics, which annotating a tree with wrappers carries along by accident.

use std::sync::Arc;

use datafusion::arrow::datatypes::DataType;
use datafusion::arrow::datatypes::Schema as ArrowSchema;
use datafusion::common::{JoinSide as DfJoinSide, JoinType, ScalarValue};
use datafusion::datasource::physical_plan::ParquetExec;
use datafusion::logical_expr::Operator;
use datafusion::physical_expr::expressions::{BinaryExpr, Column};
use datafusion::physical_expr::{PhysicalExpr, split_conjunction};
use datafusion::physical_plan::ExecutionPlan;
use datafusion::physical_plan::Partitioning;
use datafusion::physical_plan::aggregates::AggregateExec;
use datafusion::physical_plan::coalesce_batches::CoalesceBatchesExec;
use datafusion::physical_plan::coalesce_partitions::CoalescePartitionsExec;
use datafusion::physical_plan::empty::EmptyExec;
use datafusion::physical_plan::filter::FilterExec;
use datafusion::physical_plan::joins::{CrossJoinExec, HashJoinExec, NestedLoopJoinExec};
use datafusion::physical_plan::limit::{GlobalLimitExec, LocalLimitExec};
use datafusion::physical_plan::placeholder_row::PlaceholderRowExec;
use datafusion::physical_plan::projection::ProjectionExec;
use datafusion::physical_plan::repartition::RepartitionExec;
use datafusion::physical_plan::sorts::sort::SortExec;
use datafusion::physical_plan::sorts::sort_preserving_merge::SortPreservingMergeExec;
use datafusion::physical_plan::union::{InterleaveExec, UnionExec};
use datafusion::physical_plan::windows::{BoundedWindowAggExec, WindowAggExec};

use super::PerBatchSort;
use super::Translator;
use super::aggregate::aggregate;
use super::common::*;
use super::expr::translate_expr;
use super::scan_mapping::{parquet_table_name, survivor_metadata};
use crate::plan::BinaryOp;
use crate::plan::JoinWiring;
use crate::plan::PlanError;
use crate::plan::ROWMARKER;
use crate::plan::Schema;
use crate::plan::{Batching, RowGroupMeta};
use crate::plan::{Expr, NamedExpr};
use crate::plan::{
    GpuAccumulateBatchesAndSort, GpuEmpty, GpuFilter, GpuInterleave, GpuLimit, GpuLoadParquet,
    GpuMergePartitions, GpuMergeSortedPartitions, GpuNestedLoopJoin, GpuProject, GpuSort, GpuUnion,
};
use crate::plan::{GpuNode, RowInterval};
use crate::plan::{
    joined_schema, lanes, merged, one_batch_per_lane, partition, shuffled, wired_cross, wired_join,
};

pub(crate) fn node(
    t: &Translator,
    plan: &Arc<dyn ExecutionPlan>,
) -> Result<Box<dyn GpuNode>, PlanError> {
    let any = plan.as_any();

    if let Some(parquet) = any.downcast_ref::<ParquetExec>() {
        return source(t, parquet);
    }
    if let Some(filter) = any.downcast_ref::<FilterExec>() {
        let input = node(t, filter.input())?;
        let predicate = translate_expr(filter.predicate(), &filter.input().schema())?;
        let projection = filter
            .projection()
            .map(|columns| columns.iter().map(|c| *c as u32).collect());
        return Ok(Box::new(GpuFilter::new(
            input,
            predicate,
            projection,
            Schema::new(filter.schema()),
        )));
    }
    if let Some(project) = any.downcast_ref::<ProjectionExec>() {
        let input = node(t, project.input())?;
        if project.expr().is_empty() {
            // Rows and no column — what `count(*)` over a join reads (#63).
            return Ok(Box::new(GpuProject::new(
                input,
                vec![NamedExpr::new(
                    Expr::Literal(ScalarValue::Int8(Some(0))),
                    ROWMARKER,
                )],
                Schema::rowmarker(),
            )));
        }
        let input_schema = project.input().schema();
        let mut exprs = Vec::with_capacity(project.expr().len());
        for (expr, name) in project.expr() {
            exprs.push(NamedExpr::new(translate_expr(expr, &input_schema)?, name));
        }
        return Ok(Box::new(GpuProject::new(
            input,
            exprs,
            Schema::new(project.schema()),
        )));
    }
    if let Some(sort) = any.downcast_ref::<SortExec>() {
        return self::sort(t, sort);
    }
    if let Some(coalesce) = any.downcast_ref::<CoalesceBatchesExec>() {
        // The target batch size goes; batching is the engine's own concern (#139).
        // A fetch does not: DataFusion's limit pushdown parks a limit here, and
        // dropping the node with it would answer a count over three rows with the
        // count of all of them.
        if let Some(fetch) = coalesce.fetch() {
            let interval = RowInterval {
                skip: 0,
                fetch: Some(fetch as u64),
            };
            return mid_plan_limit(t, coalesce.input(), interval);
        }
        return node(t, coalesce.input());
    }
    if any.is::<GlobalLimitExec>() || any.is::<LocalLimitExec>() {
        let (input, interval) = limit_interval(plan).expect("a limit carries an interval");
        return mid_plan_limit(t, &input, interval);
    }
    if let Some(aggregate) = any.downcast_ref::<AggregateExec>() {
        return self::aggregate(t, aggregate);
    }
    if let Some(cross) = any.downcast_ref::<CrossJoinExec>() {
        let build = node(t, cross.left())?;
        let probe = node(t, cross.right())?;
        let (projection, schema) = past_rowmarkers(cross, JoinType::Inner, None);
        return wired_cross(build, probe, projection, schema);
    }
    if let Some(nested) = any.downcast_ref::<NestedLoopJoinExec>() {
        return nested_loop_join(t, nested);
    }
    if let Some(repartition) = any.downcast_ref::<RepartitionExec>() {
        return self::repartition(t, repartition);
    }
    if let Some(coalesce) = any.downcast_ref::<CoalescePartitionsExec>() {
        let input = node(t, coalesce.input())?;
        return Ok(merged(input));
    }
    if let Some(merge) = any.downcast_ref::<SortPreservingMergeExec>() {
        return sort_preserving_merge(t, merge);
    }
    if let Some(join) = any.downcast_ref::<HashJoinExec>() {
        return hash_join(t, join);
    }
    if let Some(union) = any.downcast_ref::<UnionExec>() {
        let branches = branches(t, union.inputs().iter(), &union.schema())?;
        return Ok(Box::new(GpuUnion::new(
            branches,
            Schema::new(union.schema()),
        )));
    }
    if let Some(interleave) = any.downcast_ref::<InterleaveExec>() {
        let branches = branches(t, interleave.inputs().iter(), &interleave.schema())?;
        // DataFusion interleaves where its branches share a hash, so lane p of one
        // belongs beside lane p of the next. The engine decides its own lane counts —
        // a cross join or a small source can put one branch on a single lane — and
        // branches that no longer agree have no shared distribution to interleave on.
        let first = branches[0].kind().layout().expect("a branch is not a sink");
        let agreed = branches.iter().all(|branch| {
            let layout = branch.kind().layout().expect("a branch is not a sink");
            layout.n == first.n && layout.key_distribution == first.key_distribution
        });
        let schema = Schema::new(interleave.schema());
        return Ok(if agreed {
            Box::new(GpuInterleave::new(branches, schema))
        } else {
            Box::new(GpuUnion::new(branches, schema))
        });
    }
    if any.is::<WindowAggExec>() || any.is::<BoundedWindowAggExec>() {
        return Err(PlanError::Unsupported(format!(
            "{}: window functions (#143)",
            plan.name()
        )));
    }

    if let Some(empty) = any.downcast_ref::<EmptyExec>() {
        return Ok(Box::new(GpuEmpty::new(Schema::new(empty.schema()))));
    }

    if any.is::<PlaceholderRowExec>() {
        return Err(PlanError::Unsupported(format!(
            "{}: an aggregate DataFusion answered from statistics, so there is no \
             aggregate left to translate (#158)",
            plan.name()
        )));
    }

    Err(PlanError::Unsupported(format!("plan node {}", plan.name())))
}

/// A hash repartition is the shuffle: merge the lanes into one, then scatter that one
/// into N by the same murmur3 both engines use. Round-robin carries no key, so it says
/// nothing the engine acts on and leaves no node.
pub(crate) fn repartition(
    t: &Translator,
    repartition: &RepartitionExec,
) -> Result<Box<dyn GpuNode>, PlanError> {
    let input = node(t, repartition.input())?;
    match repartition.partitioning() {
        Partitioning::Hash(exprs, n) => {
            let keys = hash_key_ordinals(exprs, &repartition.input().schema())?;
            Ok(shuffled(input, keys, *n))
        }
        // Round-robin carries no key, so it says nothing the engine acts on; an unknown
        // partitioning is a claim we cannot read, and guessing at it would be a lane
        // assignment nobody chose.
        Partitioning::RoundRobinBatch(_) => Ok(input),
        Partitioning::UnknownPartitioning(n) => Err(PlanError::Unsupported(format!(
            "a repartition into {n} lanes by an unstated rule"
        ))),
    }
}

/// An N-into-1 order-preserving merge: the per-lane sort below it stays a per-batch
/// sort, and this node is the accumulator, so no per-lane accumulator is emitted.
pub(crate) fn sort_preserving_merge(
    t: &Translator,
    merge: &SortPreservingMergeExec,
) -> Result<Box<dyn GpuNode>, PlanError> {
    let (input, keys) = match merge.input().as_any().downcast_ref::<SortExec>() {
        Some(sort) => {
            let sorted = per_batch_sort(t, sort)?;
            (sorted.node, sorted.keys)
        }
        None => {
            let input = node(t, merge.input())?;
            let keys = sort_key_ordinals(merge.expr(), &merge.input().schema())?;
            (input, keys)
        }
    };
    Ok(Box::new(GpuMergeSortedPartitions::new(
        input,
        keys,
        merge.fetch(),
    )))
}

pub(crate) fn hash_join(
    t: &Translator,
    join: &HashJoinExec,
) -> Result<Box<dyn GpuNode>, PlanError> {
    let mut keys = Vec::with_capacity(join.on().len());
    for (left, right) in join.on() {
        // Each side's key is an ordinal into that side, so each is read against that
        // side's schema.
        keys.push((
            column_ordinal_of(left, &join.left().schema(), "join key")?,
            column_ordinal_of(right, &join.right().schema(), "join key")?,
        ));
    }
    let residual = match join.filter() {
        Some(filter) => Some((
            translate_expr(filter.expression(), filter.schema())?,
            filter_column_map(filter)?,
        )),
        None => None,
    };
    keyed_join(
        t,
        join,
        JoinWiring {
            join_type: *join.join_type(),
            keys,
            residual,
            null_equals_null: join.null_equals_null(),
            projection: projected(join.projection.as_ref()),
        },
    )
}

/// The head of a hash join: `join`'s two sides translated, then wired by `plan`. The schema
/// the wiring derives is DataFusion's, or this join is refused — the wiring of a join nobody
/// wrote has no `join.schema()` to fall back on.
fn keyed_join(
    t: &Translator,
    join: &dyn ExecutionPlan,
    wiring: JoinWiring,
) -> Result<Box<dyn GpuNode>, PlanError> {
    let [left, right] = join.children()[..] else {
        unreachable!("a join has two sides")
    };
    // DataFusion collects its left input, so the build side is already left.
    let build = node(t, left)?;
    let probe = node(t, right)?;
    let derived = joined_schema(
        schema_of(build.as_ref()),
        schema_of(probe.as_ref()),
        wiring.join_type,
        wiring.projection.as_deref(),
    )?;
    agreed(
        join.name(),
        wiring.join_type,
        &derived.fields,
        &join.schema(),
    )?;
    wired_join(build, probe, wiring)
}

/// The schema the wiring derives against the one DataFusion declared, field by field: names,
/// types and nullability.
fn agreed(
    join: &str,
    join_type: JoinType,
    derived: &ArrowSchema,
    declared: &ArrowSchema,
) -> Result<(), PlanError> {
    let agrees = derived.fields().len() == declared.fields().len()
        && derived
            .fields()
            .iter()
            .zip(declared.fields().iter())
            .all(|(ours, theirs)| {
                ours.name() == theirs.name()
                    && ours.data_type() == theirs.data_type()
                    && ours.is_nullable() == theirs.is_nullable()
            });
    if agrees {
        return Ok(());
    }
    Err(PlanError::Invalid(format!(
        "{join}: the {join_type:?} join's derived schema {derived} is not DataFusion's {declared}"
    )))
}

fn schema_of(side: &dyn GpuNode) -> &Schema {
    side.kind()
        .schema()
        .expect("a translated side declares a schema")
}

/// A nested loop's `IS NOT DISTINCT FROM` conjuncts over one column of each side, as hash
/// keys under `null_equals_null`; `None` where there is none. Only those become keys, since
/// the flag is one for every key: any other conjunct stays the residual and keeps its own
/// NULL semantics. DataFusion 45 extracts only `=` as a key, so a keyless join holds no `=`
/// pair a key could have come from.
fn null_equal_keys(join: &NestedLoopJoinExec) -> Result<Option<JoinWiring>, PlanError> {
    let Some(filter) = join.filter() else {
        return Ok(None);
    };
    let side_of = |expr: &Arc<dyn PhysicalExpr>| {
        let column = expr.as_any().downcast_ref::<Column>()?;
        let index = &filter.column_indices()[column.index()];
        Some((index.side, index.index as u32))
    };
    let (mut keys, mut rest) = (Vec::new(), Vec::new());
    for conjunct in split_conjunction(filter.expression()) {
        let pair = conjunct
            .as_any()
            .downcast_ref::<BinaryExpr>()
            .filter(|binary| *binary.op() == Operator::IsNotDistinctFrom)
            .and_then(|binary| Some((side_of(binary.left())?, side_of(binary.right())?)));
        match pair {
            Some(((DfJoinSide::Left, build), (DfJoinSide::Right, probe)))
            | Some(((DfJoinSide::Right, probe), (DfJoinSide::Left, build))) => {
                keys.push((build, probe))
            }
            _ => rest.push(translate_expr(conjunct, filter.schema())?),
        }
    }
    if keys.is_empty() {
        return Ok(None);
    }
    let residual = rest
        .into_iter()
        .reduce(|left, right| Expr::binary(left, BinaryOp::And, right, DataType::Boolean));
    Ok(Some(JoinWiring {
        join_type: *join.join_type(),
        keys,
        residual: match residual {
            Some(residual) => Some((residual, filter_column_map(filter)?)),
            None => None,
        },
        null_equals_null: true,
        projection: projected(join.projection()),
    }))
}

/// Union branches are planned independently, so one column can arrive as a different
/// type per branch. The cast is a node rather than something the executor does behind
/// the plan's back (#41), and it is the same rule as everywhere else: every cast is
/// explicit. A branch named otherwise than the union is projected too, its references
/// renamed: nothing re-checks a forwarder's names on the device.
pub(crate) fn branches<'a>(
    t: &Translator,
    inputs: impl Iterator<Item = &'a Arc<dyn ExecutionPlan>>,
    declared: &ArrowSchema,
) -> Result<Vec<Box<dyn GpuNode>>, PlanError> {
    let mut branches = Vec::new();
    for input in inputs {
        let translated = node(t, input)?;
        branches.push(cast_branch(translated, &input.schema(), declared));
    }
    Ok(branches)
}

pub(crate) fn cast_branch(
    branch: Box<dyn GpuNode>,
    schema: &ArrowSchema,
    declared: &ArrowSchema,
) -> Box<dyn GpuNode> {
    // A type that differs needs a cast, and a name that differs a rename: a union forwards its
    // branches' batches as they are, and the node above reads them by the union's names.
    let differs = schema
        .fields()
        .iter()
        .zip(declared.fields().iter())
        .any(|(field, out)| field.data_type() != out.data_type() || field.name() != out.name());
    if !differs {
        return branch;
    }
    let exprs: Vec<NamedExpr> = schema
        .fields()
        .iter()
        .zip(declared.fields().iter())
        .enumerate()
        .map(|(index, (field, out))| {
            let column = Expr::column(index as u32, field.name());
            let expr = if field.data_type() == out.data_type() {
                column
            } else {
                Expr::Cast {
                    expr: Box::new(column),
                    target: out.data_type().clone(),
                }
            };
            NamedExpr::new(expr, out.name())
        })
        .collect();
    Box::new(GpuProject::new(
        branch,
        exprs,
        Schema::new(Arc::new(declared.clone())),
    ))
}

/// Sources are reached in one order, left to right, so figures given per source are consumed
/// in that order — the order the estimator indexes them in.
pub(crate) fn batching_for_source(t: &Translator) -> Batching {
    let seq = t.next_source.get();
    t.next_source.set(seq + 1);
    match (t.batching, t.source_targets.get(seq)) {
        (Batching::Sized { .. }, Some(target)) => Batching::Sized {
            target_batch_bytes: *target as usize,
        },
        (batching, _) => batching,
    }
}

/// The small-table rule: a source under the threshold plans one lane whatever the
/// target, and the nodes a one-lane region does not need are then never emitted. It
/// bites only while batching is on, which is what makes the threshold mean anything.
pub(crate) fn lanes_for(t: &Translator, survivors: &[RowGroupMeta], limit: Option<usize>) -> usize {
    // A limit DataFusion pushed into the scan is a cut over the scan's rows in order, and
    // rows from several lanes have no order a cut could follow: one lane, under the mode's
    // own mapping. The `GpuLimit` above it, or the unload, makes the cut.
    if limit.is_some() {
        return 1;
    }
    let bytes: u64 = survivors.iter().map(|group| group.bytes).sum();
    match t.batching {
        // With one batch per lane there is nothing for a size threshold to size, so the
        // rule that drops a source to one lane has nothing to act on either.
        Batching::Off => t.target_partitions,
        _ if bytes < t.small_table_bytes => 1,
        _ => t.target_partitions,
    }
}

/// A scan, and above it the cut DataFusion pushed into it. The loader is one lane over the
/// row groups the cut needs, under the mode's own mapping; the limit cuts the batch that
/// straddles `n`, and once it is satisfied the driver's hold on its subtree stops the scan.
pub(crate) fn source(t: &Translator, parquet: &ParquetExec) -> Result<Box<dyn GpuNode>, PlanError> {
    let loader = loader(t, parquet)?;
    Ok(match pushed_limit(parquet) {
        Some(interval) => Box::new(GpuLimit::new(loader, interval)),
        None => loader,
    })
}

/// The loader alone, whatever DataFusion pushed into the scan: a limited scan's survivors
/// cut to the prefix that reaches the limit, before the mapping sees them.
fn loader(t: &Translator, parquet: &ParquetExec) -> Result<Box<dyn GpuNode>, PlanError> {
    let config = parquet.base_config();
    let mut scan = survivor_metadata(parquet)?;
    if let Some(n) = config.limit {
        scan.groups = covering_prefix(scan.groups, n as u64);
    }
    // #282: no survivor — every row group pruned, or a file with none — is one lane with no
    // batch, and each node above answers what it owes over nothing. The mapping is never `[]`,
    // which the validator refuses as no lanes. The source's slot is still taken: targets
    // address sources by their order.
    let batching = batching_for_source(t);
    let partition_groups = match scan.groups.is_empty() {
        true => vec![Vec::new()],
        false => partition(
            &scan.groups,
            lanes_for(t, &scan.groups, config.limit),
            batching,
        )?,
    };

    let projection: Vec<u32> = match &config.projection {
        Some(columns) => columns.iter().map(|c| *c as u32).collect(),
        None => (0..config.file_schema.fields().len() as u32).collect(),
    };
    // A scan of no column declares the marker itself: a project cannot go below it (#63).
    let schema = match projection.is_empty() {
        true => Schema::rowmarker(),
        false => Schema::new(parquet.schema()),
    };
    Ok(Box::new(GpuLoadParquet::new(
        parquet_table_name(parquet).unwrap_or_default(),
        projection,
        partition_groups,
        &scan,
        schema,
        batching,
    )))
}

/// The shortest prefix of `groups` whose rows reach `n`, and never fewer than one group, so
/// the mapping has a group to address when `n` is 0. A scan's cut is its first `n` rows,
/// and the metadata says where they are; the readers return every row of a group they read,
/// so the groups after the prefix hold none of them. Without this a single-batch mode reads
/// the whole file for `LIMIT 10`.
///
/// The scan's `can_be_null` is not recomputed, so it stays ORed over every survivor and a
/// column nullable only in a dropped group is still claimed nullable. That is the safe
/// direction — `planner/nulls.rs` spends a false positive on a refusal and a false negative
/// on a wrong answer — and it is also what the scan claimed before any trim existed.
fn covering_prefix(mut groups: Vec<RowGroupMeta>, n: u64) -> Vec<RowGroupMeta> {
    let mut rows = 0;
    let keep = groups
        .iter()
        .position(|group| {
            rows += group.rows;
            rows >= n
        })
        .map_or(groups.len(), |last| last + 1);
    groups.truncate(keep);
    groups
}

/// The limit DataFusion pushed into the scan, as the cut it means: the first `n` rows. It
/// pushes `skip + fetch` and keeps a limit node above for any skip, so the cut carries none.
fn pushed_limit(parquet: &ParquetExec) -> Option<RowInterval> {
    parquet.base_config().limit.map(|n| RowInterval {
        skip: 0,
        fetch: Some(n as u64),
    })
}

/// What the unload reads, and the cut DataFusion pushed into a scan with nothing between it
/// and the root. That cut is root-adjacent, so it is the unload's interval and not a node —
/// a `GpuLimit` feeding only the sink is refused by the validator. The descent passes what
/// `node` translates to no node above a one-lane scan: a `CoalescePartitionsExec`, a
/// `CoalesceBatchesExec` without a fetch, and a round-robin `RepartitionExec`. Any other
/// shape translates as usual.
pub(crate) fn unload_input(
    t: &Translator,
    plan: &Arc<dyn ExecutionPlan>,
) -> Result<(Box<dyn GpuNode>, Option<RowInterval>), PlanError> {
    let any = plan.as_any();
    if let Some(parquet) = any.downcast_ref::<ParquetExec>() {
        return Ok((loader(t, parquet)?, pushed_limit(parquet)));
    }
    if let Some(coalesce) = any.downcast_ref::<CoalescePartitionsExec>() {
        let (input, pushed) = unload_input(t, coalesce.input())?;
        return Ok((merged(input), pushed));
    }
    if let Some(coalesce) = any.downcast_ref::<CoalesceBatchesExec>()
        && coalesce.fetch().is_none()
    {
        return unload_input(t, coalesce.input());
    }
    if let Some(repartition) = any.downcast_ref::<RepartitionExec>()
        && matches!(repartition.partitioning(), Partitioning::RoundRobinBatch(_))
    {
        return unload_input(t, repartition.input());
    }
    Ok((node(t, plan)?, None))
}

/// A sort becomes a per-batch sort plus the accumulator that makes the whole stream
/// ordered, and the `fetch` is replicated onto both: the top n of a union is the top
/// n of each part's top n, which is what keeps a top-N memory-bounded.
pub(crate) fn sort(t: &Translator, sort: &SortExec) -> Result<Box<dyn GpuNode>, PlanError> {
    let sorted = per_batch_sort(t, sort)?;
    Ok(Box::new(GpuAccumulateBatchesAndSort::new(
        sorted.node,
        sorted.keys,
        sorted.fetch,
    )))
}

/// The per-batch half of the decomposition, without deciding which accumulator goes
/// above it: one lane's stream sorted is an accumulate-and-sort, an N-into-1 is a
/// merge, and only the parent knows which it needs.
pub(crate) fn per_batch_sort(t: &Translator, sort: &SortExec) -> Result<PerBatchSort, PlanError> {
    let input = node(t, sort.input())?;
    let keys = sort_key_ordinals(sort.expr(), &sort.input().schema())?;
    let fetch = sort.fetch();
    Ok(PerBatchSort {
        node: Box::new(GpuSort::new(input, keys.clone(), fetch)),
        keys,
        fetch,
    })
}

/// Mid-plan, the interval is a real node over a one-lane stream. Its input is NOT
/// required to be one batch: requiring that would read the whole of a subquery's
/// table to answer for a hundred rows.
pub(crate) fn mid_plan_limit(
    t: &Translator,
    input: &Arc<dyn ExecutionPlan>,
    interval: RowInterval,
) -> Result<Box<dyn GpuNode>, PlanError> {
    let mut input = node(t, input)?;
    if lanes(input.as_ref()) > 1 {
        input = Box::new(GpuMergePartitions::new(input));
    }
    Ok(Box::new(GpuLimit::new(input, interval)))
}

/// A join's build side is always one batch, and the planner is what makes it one.
pub(crate) fn build_side(
    t: &Translator,
    plan: &Arc<dyn ExecutionPlan>,
) -> Result<Box<dyn GpuNode>, PlanError> {
    Ok(one_batch_per_lane(merged(node(t, plan)?)))
}

pub(crate) fn nested_loop_join(
    t: &Translator,
    join: &NestedLoopJoinExec,
) -> Result<Box<dyn GpuNode>, PlanError> {
    let join_type = *join.join_type();
    if let Some(wiring) = null_equal_keys(join)? {
        return keyed_join(t, join, wiring);
    }
    // DataFusion uses a nested-loop join with no predicate where the product itself is
    // what the query asked for — tpcds q9 pairs one-row aggregates that way. Only an
    // Inner is a cross join by another name: every other type owes its preserved side
    // rows a cross join never emits, so it keeps the node and joins over `true`.
    let (predicate, filter_columns) = match join.filter() {
        None if join_type == JoinType::Inner => {
            let (projection, schema) =
                past_rowmarkers(join, join_type, projected(join.projection()));
            let build = node(t, join.left())?;
            let probe = node(t, join.right())?;
            return wired_cross(build, probe, projection, schema);
        }
        None => (Expr::Literal(ScalarValue::Boolean(Some(true))), Vec::new()),
        // The filter is written against a table of its own, so its ordinals travel with
        // the map that says which side each of them came from.
        Some(filter) => (
            translate_expr(filter.expression(), filter.schema())?,
            filter_column_map(filter)?,
        ),
    };
    let build = build_side(t, join.left())?;
    let probe = merged(node(t, join.right())?);
    let (projection, schema) = past_rowmarkers(join, join_type, projected(join.projection()));
    Ok(Box::new(GpuNestedLoopJoin::new(
        build,
        probe,
        join_type,
        predicate,
        filter_columns,
        projection,
        schema,
    )))
}

#[cfg(test)]
mod tests;
