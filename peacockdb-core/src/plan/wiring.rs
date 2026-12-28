//! How a join is wired over sides already built: the lanes the sides are put in, #137's
//! filters and the build's one batch per lane, and what the null analysis they read answers.
//!
//! GpuNodes in, GpuNodes out, so the translator wires a join DataFusion wrote by the same
//! functions the optimizer wires one it orders. The remap of the loaders is here too: what a
//! target changes in a tree is its loaders' mappings, and nothing about how it is wired.

use std::sync::Arc;

use datafusion::arrow::datatypes::{DataType, Field, FieldRef, Schema as ArrowSchema};
use datafusion::common::JoinType;

use super::{BatchLayout, Batching, KeyDistribution, PlanDag, PlanError, Schema};
use super::{BinaryOp, Expr, UnaryOp};
use super::{
    GpuCoalesceAllBatches, GpuCrossJoin, GpuEmitPartitions, GpuFilter, GpuHashJoin, GpuLoadParquet,
    GpuMergePartitions,
};
use super::{GpuNode, NodeRef, as_node_ref};
use super::{JoinFilterColumn, JoinSide, JoinWiring, Shuffle, Unwired};
use super::{check_filter_columns, check_keys, check_projection, unpadded_sides};
use super::{emitted_columns, emitted_sides, null_key_droppable, partition, rebuild, scan_of};

pub(crate) fn lanes(node: &dyn GpuNode) -> usize {
    node.kind().layout().expect("a sink cannot be an input").n
}

pub(crate) fn batches(node: &dyn GpuNode) -> BatchLayout {
    node.kind()
        .layout()
        .expect("a sink cannot be an input")
        .batch_layout
}

/// The shuffle, as both halves: nothing to merge below one lane, and a lane that
/// arrived as one batch per lane is worth re-coalescing so the scatter is one call
/// rather than one per lane's batch.
pub(crate) fn shuffled(input: Box<dyn GpuNode>, keys: Vec<u32>, n: usize) -> Box<dyn GpuNode> {
    let was_single_batch = batches(input.as_ref()) == BatchLayout::SingleBatch;
    let mut input = merged(input);
    if was_single_batch && batches(input.as_ref()) != BatchLayout::SingleBatch {
        input = Box::new(GpuCoalesceAllBatches::new(input));
    }
    Box::new(GpuEmitPartitions::new(input, keys, n))
}

/// A merge over one lane is not a no-op to be optimized away later — it is a node
/// this plan does not have, and the golden shows it as one.
pub(crate) fn merged(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    if lanes(input.as_ref()) > 1 {
        Box::new(GpuMergePartitions::new(input))
    } else {
        input
    }
}

/// A join's build side is one batch per lane, and the planner is what makes it one.
pub(crate) fn one_batch_per_lane(build: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    if batches(build.as_ref()) != BatchLayout::SingleBatch {
        Box::new(GpuCoalesceAllBatches::new(build))
    } else {
        build
    }
}

/// Lane p of one side holds what can match lane p of the other only if both were scattered
/// on their own join keys, in key order — equal lane counts are not the same fact, and two
/// four-lane scans agree on nothing.
pub(crate) fn co_partitioned(
    build: &dyn GpuNode,
    probe: &dyn GpuNode,
    keys: &[(u32, u32)],
) -> bool {
    let scattered_on = |node: &dyn GpuNode, on: Vec<u32>| {
        let layout = node.kind().layout().expect("a sink cannot be an input");
        layout.n == 1 || layout.key_distribution == KeyDistribution::ByHash { hash_keys: on }
    };
    lanes(build) == lanes(probe)
        && scattered_on(build, keys.iter().map(|(b, _)| *b).collect())
        && scattered_on(probe, keys.iter().map(|(_, p)| *p).collect())
}

/// #137: a NULL key matches nothing on a side whose unmatched rows are never emitted, so
/// where the data can hold one it is dropped before the shuffle instead of skewing the one
/// lane every NULL hashes to.
pub(crate) fn drop_null_keys_below_shuffle(
    side: Box<dyn GpuNode>,
    keys: &[u32],
) -> Box<dyn GpuNode> {
    // Whether this side shuffles here is a question about the TRANSLATED top, not about
    // DataFusion's: a hash `RepartitionExec` always arrives wrapped in a
    // `CoalesceBatchesExec` (`coalesce_batches.rs:57-80`) that translation drops.
    if side.as_any().downcast_ref::<GpuEmitPartitions>().is_none() {
        return side;
    }
    let n = lanes(side.as_ref());
    let emit = side
        .into_any_box()
        .downcast::<GpuEmitPartitions>()
        .expect("the downcast above answered");
    let (input, hash_keys) = emit.into_parts();
    let Some((predicate, _)) = null_key_predicate(input.as_ref(), keys) else {
        // Every key holds no NULL in the data: nothing to drop, and the plan does not move.
        return Box::new(GpuEmitPartitions::new(input, hash_keys, n));
    };
    let schema = input
        .kind()
        .schema()
        .cloned()
        .expect("a shuffle's input declares a schema");
    let filtered = Box::new(GpuFilter::new(input, predicate, None, schema));
    Box::new(GpuEmitPartitions::new(filtered, hash_keys, n))
}

/// The `IS NOT NULL` tests #137 makes over `input` for the `keys` that can hold a NULL, joined by
/// `AND`, and those keys. `None` where no key can hold one.
fn null_key_predicate(input: &dyn GpuNode, keys: &[u32]) -> Option<(Expr, Vec<u32>)> {
    let nullable = can_be_null(input);
    let schema = input
        .kind()
        .schema()
        .expect("a shuffle's input declares a schema");
    let tested: Vec<u32> = keys
        .iter()
        .copied()
        .filter(|key| nullable[*key as usize])
        .collect();
    let tests = tested.iter().map(|key| {
        Expr::unary(
            UnaryOp::IsNotNull,
            Expr::column(*key, schema.fields.field(*key as usize).name()),
        )
    });
    let predicate =
        tests.reduce(|left, right| Expr::binary(left, BinaryOp::And, right, DataType::Boolean))?;
    Some((predicate, tested))
}

fn nullable_at(columns: &[bool], ordinal: u32) -> bool {
    columns.get(ordinal as usize).copied().unwrap_or(true)
}

/// Per output column of this node, whether it can be NULL, read off the data and not the
/// declared types — every column in both benchmarks is declared nullable, keys included.
/// Where it cannot decide, a column is possibly-NULL: a false positive costs a refusal or a
/// filter, a false negative a wrong answer.
pub(crate) fn can_be_null(node: &dyn GpuNode) -> Vec<bool> {
    let width = node
        .kind()
        .schema()
        .map_or(0, |schema| schema.fields.fields().len());
    let child = |index: usize| -> Vec<bool> {
        node.children()
            .get(index)
            .map(|child| can_be_null(*child))
            .unwrap_or_default()
    };

    match as_node_ref(node) {
        // The leaf: what the surviving row groups actually hold.
        NodeRef::LoadParquet(load) => load.can_be_null.clone(),
        // No row, so no NULL.
        NodeRef::Empty(_) => vec![false; width],

        // A projection re-numbers columns and can compute new ones, so each is its own
        // question; a filter's projection is the same question over a subset.
        NodeRef::Project(project) => project
            .exprs
            .iter()
            .map(|named| expr_can_be_null(&named.expr, &child(0)))
            .collect(),
        NodeRef::Filter(filter) => {
            let input = child(0);
            match &filter.projection {
                Some(kept) => kept.iter().map(|c| nullable_at(&input, *c)).collect(),
                None => input,
            }
        }

        // Rows move, are dropped or are re-ordered; a column that could not be NULL below
        // still cannot be above.
        NodeRef::Sort(_)
        | NodeRef::AccumulateBatchesAndSort(_)
        | NodeRef::MergeSortedPartitions(_)
        | NodeRef::CoalesceAllBatches(_)
        | NodeRef::MergePartitions(_)
        | NodeRef::EmitPartitions(_)
        | NodeRef::Limit(_)
        | NodeRef::HoldBuffer(_)
        | NodeRef::Unload(_) => child(0),

        // Branches disagree by column, so a column is nullable if it is in any branch.
        NodeRef::Union(_) | NodeRef::Interleave(_) => {
            let mut columns = vec![false; width];
            for index in 0..node.children().len() {
                for (position, nullable) in child(index).iter().enumerate() {
                    if position < columns.len() {
                        columns[position] |= *nullable;
                    }
                }
            }
            columns
        }

        // A group key cannot become NULL by being grouped on — except where a grouping set
        // substitutes one deliberately, which the plan already carries as null_exprs. An
        // aggregate's own output can be NULL: a sum over no rows is.
        NodeRef::Aggregate(aggregate) => aggregate_can_be_null(&aggregate.body, &child(0), width),
        NodeRef::AggregateBatches(aggregate) => {
            aggregate_can_be_null(&aggregate.body, &child(0), width)
        }

        // Which side a type pads is a property of the type, not of how the rows were
        // paired, so a hash join and a nested loop answer through the same rule.
        NodeRef::Join(join) => join_output_can_be_null(
            join.join_type,
            join.projection.as_ref(),
            &child(0),
            &child(1),
        ),
        NodeRef::NestedLoopJoin(join) => join_output_can_be_null(
            join.join_type,
            join.projection.as_ref(),
            &child(0),
            &child(1),
        ),
        NodeRef::CrossJoin(join) => join_output_can_be_null(
            JoinType::Inner,
            join.projection.as_ref(),
            &child(0),
            &child(1),
        ),
    }
}

/// A join's output: the joined table the type produces, narrowed by the projection that
/// selects from it. An outer join null-pads the side it does not preserve, and the
/// projection's ordinals index the padded table rather than either side.
fn join_output_can_be_null(
    join_type: JoinType,
    projection: Option<&Vec<u32>>,
    build: &[bool],
    probe: &[bool],
) -> Vec<bool> {
    let joined = joined_can_be_null(join_type, build, probe);
    match projection {
        Some(kept) => kept.iter().map(|c| nullable_at(&joined, *c)).collect(),
        None => joined,
    }
}

/// The joined table, before any projection: build columns then probe columns, with the
/// unpreserved side padded. The semi family emits one side only.
fn joined_can_be_null(join_type: JoinType, build: &[bool], probe: &[bool]) -> Vec<bool> {
    let padded = |columns: &[bool]| vec![true; columns.len()];
    match join_type {
        JoinType::Inner => [build.to_vec(), probe.to_vec()].concat(),
        JoinType::Left => [build.to_vec(), padded(probe)].concat(),
        JoinType::Right => [padded(build), probe.to_vec()].concat(),
        JoinType::Full => [padded(build), padded(probe)].concat(),
        JoinType::LeftSemi | JoinType::LeftAnti => build.to_vec(),
        JoinType::RightSemi | JoinType::RightAnti => probe.to_vec(),
        // The mark column is a boolean the join computes and never NULL.
        JoinType::LeftMark => [build.to_vec(), vec![false]].concat(),
    }
}

fn aggregate_can_be_null(body: &super::AggregateBody, input: &[bool], width: usize) -> Vec<bool> {
    let mut columns: Vec<bool> = body
        .group_by
        .iter()
        .map(|key| expr_can_be_null(key, input))
        .collect();
    // A grouping set substitutes NULL for the keys it excludes, so any key some set drops
    // can be NULL in the output — and the grouping id itself never is.
    for mask in &body.grouping_sets {
        for (position, dropped) in mask.iter().enumerate() {
            if *dropped && position < columns.len() {
                columns[position] = true;
            }
        }
    }
    if !body.grouping_sets.is_empty() {
        columns.push(false);
    }
    // Everything the aggregators and the finalize expressions produce: a sum over no rows
    // is NULL, and a stddev under its ddof is NULL by construction.
    columns.resize(width.max(columns.len()), true);
    columns.truncate(width);
    columns
}

/// An expression can be NULL unless every path to a value is known not to be. A bare column
/// asks its input; an operator asks its operands; anything this does not model says yes.
fn expr_can_be_null(expr: &Expr, input: &[bool]) -> bool {
    match expr {
        Expr::Column(reference) => nullable_at(input, reference.index),
        Expr::Literal(value) => value.is_null(),
        Expr::Binary { left, right, .. } => {
            expr_can_be_null(left, input) || expr_can_be_null(right, input)
        }
        Expr::Cast { expr, .. } => expr_can_be_null(expr, input),
        // A predicate answers true or false about a NULL rather than becoming one.
        Expr::Unary { op, arg } => match op {
            UnaryOp::IsNull | UnaryOp::IsNotNull => false,
            _ => expr_can_be_null(arg, input),
        },
        // No ELSE is an implicit NULL, and every branch is a value the CASE can return.
        Expr::Case {
            when_then,
            else_expr,
            ..
        } => match else_expr {
            None => true,
            Some(otherwise) => {
                expr_can_be_null(otherwise, input)
                    || when_then
                        .iter()
                        .any(|(_, then)| expr_can_be_null(then, input))
            }
        },
        Expr::Like { expr, pattern, .. } => {
            expr_can_be_null(expr, input) || expr_can_be_null(pattern, input)
        }
        // coalesce is the shape that makes a general rule wrong here, so this does not
        // guess: a function's result is possibly-NULL.
        Expr::ScalarFunction { .. } => true,
    }
}

/// A side's schema, or the refusal of a sink as a side: the optimizer's wiring can hand one
/// over, and a join over it has nothing to key on (design section 3.2).
fn side_schema<'a>(side: &str, node: &'a dyn GpuNode) -> Result<&'a Schema, PlanError> {
    match (node.kind().layout(), node.kind().schema()) {
        (Some(_), Some(schema)) => Ok(schema),
        _ => Err(PlanError::Invalid(format!(
            "the {side} side is {}, a sink: it declares no layout and no schema to join on",
            node.name()
        ))),
    }
}

pub(crate) fn wired_join(
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
    wiring: JoinWiring,
) -> Result<Box<dyn GpuNode>, PlanError> {
    wired(build, probe, wiring, None)
}

/// The written root's names and nullability stand where the derived types agree: a reordered
/// cluster pads its sides otherwise, and the plan above reads the root's schema.
pub(crate) fn wired_join_as(
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
    wiring: JoinWiring,
    schema: Schema,
) -> Result<Box<dyn GpuNode>, PlanError> {
    wired(build, probe, wiring, Some(schema))
}

fn wired(
    mut build: Box<dyn GpuNode>,
    mut probe: Box<dyn GpuNode>,
    wiring: JoinWiring,
    given: Option<Schema>,
) -> Result<Box<dyn GpuNode>, PlanError> {
    let JoinWiring {
        join_type,
        keys,
        residual,
        null_equals_null,
        projection,
    } = wiring;
    let build_schema = side_schema("build", build.as_ref())?.clone();
    let probe_schema = side_schema("probe", probe.as_ref())?.clone();
    // Checked before anything is wired: `drop_null_keys_below_shuffle` indexes by key.
    check_keys(&keys, &build_schema, &probe_schema)?;
    if let Some((filter, columns)) = &residual {
        check_filter_columns("GpuHashJoin", filter, columns, &build_schema, &probe_schema)?;
    }
    check_projection(
        "GpuHashJoin",
        join_type,
        projection.as_ref(),
        &build_schema,
        &probe_schema,
    )?;
    let derived = joined_schema(
        &build_schema,
        &probe_schema,
        join_type,
        projection.as_deref(),
    )?;
    let schema = match given {
        None => derived,
        Some(given) => {
            let types = |s: &Schema| -> Vec<DataType> {
                s.fields
                    .fields()
                    .iter()
                    .map(|f| f.data_type().clone())
                    .collect()
            };
            if types(&given) != types(&derived) {
                return Err(PlanError::Invalid(format!(
                    "the join emits {:?}, and the schema it is given holds {:?}",
                    types(&derived),
                    types(&given)
                )));
            }
            given
        }
    };

    if !co_partitioned(build.as_ref(), probe.as_ref(), &keys) {
        // DataFusion broadcasts a small build side rather than hashing both, so the
        // sides are not co-located and the engine has no broadcast to do it with
        // (#140). One lane is what is left.
        build = merged(build);
        probe = merged(probe);
    }
    // #137, before the build is coalesced: the key ordinals index each side's own output,
    // which is the shuffle's input schema.
    if !null_equals_null {
        let (drop_build, drop_probe) = null_key_droppable(join_type);
        if drop_build {
            let ordinals: Vec<u32> = keys.iter().map(|(build, _)| *build).collect();
            build = drop_null_keys_below_shuffle(build, &ordinals);
        }
        if drop_probe {
            let ordinals: Vec<u32> = keys.iter().map(|(_, probe)| *probe).collect();
            probe = drop_null_keys_below_shuffle(probe, &ordinals);
        }
    }
    let build = one_batch_per_lane(build);
    let (filter, filter_columns) = match residual {
        Some((filter, columns)) => (Some(filter), columns),
        None => (None, Vec::new()),
    };
    Ok(Box::new(GpuHashJoin::new(
        build,
        probe,
        join_type,
        keys,
        filter,
        filter_columns,
        null_equals_null,
        projection,
        schema,
    )))
}

/// DataFusion's `build_join_schema`, then its projection: the field of a side the type pads
/// is the side's own made nullable, and a schema's metadata is the build's then the probe's.
pub(crate) fn joined_schema(
    build: &Schema,
    probe: &Schema,
    join_type: JoinType,
    projection: Option<&[u32]>,
) -> Result<Schema, PlanError> {
    let unpadded = unpadded_sides(join_type);
    let fields_of = |schema: &Schema, side: JoinSide| -> Vec<FieldRef> {
        let padded = !unpadded.contains(&side);
        schema
            .fields
            .fields()
            .iter()
            .map(|field| match padded {
                true => Arc::new(field.as_ref().clone().with_nullable(true)),
                false => Arc::clone(field),
            })
            .collect()
    };
    let (with_build, with_probe) = emitted_sides(join_type);
    let mut fields = Vec::new();
    if with_build {
        fields.extend(fields_of(build, JoinSide::Build));
    }
    if with_probe {
        fields.extend(fields_of(probe, JoinSide::Probe));
    }
    if join_type == JoinType::LeftMark {
        fields.push(Arc::new(Field::new("mark", DataType::Boolean, false)));
    }
    let fields = match projection {
        None => fields,
        Some(columns) => {
            let mut kept = Vec::with_capacity(columns.len());
            for ordinal in columns {
                let field = fields.get(*ordinal as usize).ok_or_else(|| {
                    PlanError::Invalid(format!(
                        "projected column @{ordinal} is past the {} a {join_type:?} join emits",
                        fields.len()
                    ))
                })?;
                kept.push(Arc::clone(field));
            }
            kept
        }
    };
    let metadata = build
        .fields
        .metadata()
        .clone()
        .into_iter()
        .chain(probe.fields.metadata().clone())
        .collect();
    Ok(Schema::new(Arc::new(ArrowSchema::new_with_metadata(
        fields, metadata,
    ))))
}

/// A swap that missed a mirror would drop NULL keys on a side the join preserves
/// (`null_key_droppable`) and lose its rows, which no check below the answer notices.
pub(crate) fn swapped(
    wiring: &JoinWiring,
    build_width: usize,
    probe_width: usize,
) -> Result<JoinWiring, PlanError> {
    let join_type = mirrored(wiring.join_type)?;
    // Only a type that emits both sides moves a column: a one-sided one emits the same
    // relation from the other side.
    let both = emitted_sides(wiring.join_type) == (true, true);
    let width = emitted_columns(wiring.join_type, build_width, probe_width);
    let moved = |ordinal: &u32| -> Result<u32, PlanError> {
        let at = *ordinal as usize;
        if at >= width {
            return Err(PlanError::Invalid(format!(
                "projected column @{ordinal} is past the {width} a {:?} join emits",
                wiring.join_type
            )));
        }
        Ok(match (both, at < build_width) {
            (true, true) => (probe_width + at) as u32,
            (true, false) => (at - build_width) as u32,
            (false, _) => *ordinal,
        })
    };
    let projection = match (&wiring.projection, both) {
        (Some(columns), _) => Some(columns.iter().map(moved).collect::<Result<_, _>>()?),
        (None, true) => Some(
            (0..width as u32)
                .map(|ordinal| moved(&ordinal))
                .collect::<Result<_, _>>()?,
        ),
        (None, false) => None,
    };
    let residual = wiring.residual.as_ref().map(|(filter, columns)| {
        let exchanged = columns
            .iter()
            .map(|column| JoinFilterColumn {
                side: match column.side {
                    JoinSide::Build => JoinSide::Probe,
                    JoinSide::Probe => JoinSide::Build,
                },
                index: column.index,
            })
            .collect();
        (filter.clone(), exchanged)
    });
    Ok(JoinWiring {
        join_type,
        keys: wiring
            .keys
            .iter()
            .map(|(build, probe)| (*probe, *build))
            .collect(),
        residual,
        null_equals_null: wiring.null_equals_null,
        projection,
    })
}

pub(crate) fn mirrored(join_type: JoinType) -> Result<JoinType, PlanError> {
    Ok(match join_type {
        JoinType::Inner => JoinType::Inner,
        JoinType::Full => JoinType::Full,
        JoinType::Left => JoinType::Right,
        JoinType::Right => JoinType::Left,
        JoinType::LeftSemi => JoinType::RightSemi,
        JoinType::RightSemi => JoinType::LeftSemi,
        JoinType::LeftAnti => JoinType::RightAnti,
        JoinType::RightAnti => JoinType::LeftAnti,
        JoinType::LeftMark => {
            return Err(PlanError::Unsupported(
                "a LeftMark join's sides cannot be swapped: no type emits the probe side and \
                 a mark"
                    .to_string(),
            ));
        }
    })
}

pub(crate) fn wired_cross(
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
    projection: Option<Vec<u32>>,
    schema: Schema,
) -> Result<Box<dyn GpuNode>, PlanError> {
    check_projection(
        "GpuCrossJoin",
        JoinType::Inner,
        projection.as_ref(),
        side_schema("build", build.as_ref())?,
        side_schema("probe", probe.as_ref())?,
    )?;
    // With no key to co-locate on, both sides are one lane — the probe as much as the
    // build, though only the build is also one batch.
    Ok(Box::new(GpuCrossJoin::new(
        one_batch_per_lane(merged(build)),
        merged(probe),
        projection,
        schema,
    )))
}

/// A loader keeps its survivors, its lane count and its scan whatever its target: lane counts
/// come from row counts and pushed limits, so the target reaches its mapping and nothing else
/// in the tree.
pub(crate) fn remap_loaders(
    tree: &dyn GpuNode,
    targets: &[u64],
) -> Result<Box<dyn GpuNode>, PlanError> {
    let dag = PlanDag::of(&[tree]);
    let loaders: Vec<*const GpuLoadParquet> = dag
        .in_post_order()
        .into_iter()
        .filter_map(|at| match as_node_ref(dag.nodes[at].node) {
            NodeRef::LoadParquet(load) => Some(load as *const GpuLoadParquet),
            _ => None,
        })
        .collect();
    if loaders.len() != targets.len() {
        return Err(PlanError::Invalid(format!(
            "{} targets for {} loaders: the estimator sizes the loaders in post-order, so the \
             two no longer describe one tree",
            targets.len(),
            loaders.len()
        )));
    }
    remapped(tree, &loaders, targets)
}

fn remapped(
    node: &dyn GpuNode,
    loaders: &[*const GpuLoadParquet],
    targets: &[u64],
) -> Result<Box<dyn GpuNode>, PlanError> {
    let NodeRef::LoadParquet(load) = as_node_ref(node) else {
        let children = node
            .children()
            .into_iter()
            .map(|child| remapped(child, loaders, targets))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(rebuild(node, children));
    };
    let at = loaders
        .iter()
        .position(|loader| std::ptr::eq(*loader, load))
        .expect("every loader of the tree is in its post-order");
    let batching = Batching::Sized {
        target_batch_bytes: targets[at] as usize,
    };
    // #282: a loader with no survivor keeps its one lane with no batch, as translated.
    let mapping = match load.survivors.is_empty() {
        true => vec![Vec::new()],
        false => partition(&load.survivors, load.partition_groups.len(), batching)?,
    };
    let schema = node
        .kind()
        .schema()
        .expect("a loader declares a schema")
        .clone();
    Ok(Box::new(GpuLoadParquet::new(
        load.table.clone(),
        load.projection.clone(),
        mapping,
        &scan_of(load),
        schema,
        batching,
    )))
}

pub(crate) fn unwire(join: &GpuHashJoin) -> Unwired<'_> {
    let mut sides: [&dyn GpuNode; 2] = [join.build.as_ref(), join.probe.as_ref()];
    let mut taken = [0, 0];
    // 1: `one_batch_per_lane` coalesces a build that is not one batch per lane.
    let coalesced = match as_node_ref(sides[0]) {
        NodeRef::CoalesceAllBatches(coalesce) => {
            batches(coalesce.input.as_ref()) != BatchLayout::SingleBatch
        }
        _ => false,
    };
    if coalesced {
        (sides[0], taken[0]) = (sides[0].children()[0], 1);
    }
    // 2: `merged` over each side, where the sides below are not co-partitioned.
    let below = sides.map(|side| merged_input(side).unwrap_or(side));
    let apart = !co_partitioned(below[0], below[1], &join.keys);
    let merged = sides.map(|side| apart && merged_input(side).is_some());
    let droppable: [bool; 2] = null_key_droppable(join.join_type).into();
    let mut null_keys = [Vec::new(), Vec::new()];
    let mut shuffles = [None, None];
    for at in 0..2 {
        if merged[at] {
            (sides[at], taken[at]) = (below[at], taken[at] + 1);
        }
        // 3: the emit of `shuffled`.
        let NodeRef::EmitPartitions(emit) = as_node_ref(sides[at]) else {
            continue;
        };
        (sides[at], taken[at]) = (emit.input.as_ref(), taken[at] + 1);
        // 4: #137's filter, which `drop_null_keys_below_shuffle` puts on an emit at the side's top.
        if !join.null_equals_null && droppable[at] && !merged[at] {
            let keys: Vec<u32> = join.keys.iter().map(|pair| [pair.0, pair.1][at]).collect();
            if let Some(tested) = null_key_filter(sides[at], &keys) {
                (sides[at], taken[at]) = (sides[at].children()[0], taken[at] + 1);
                null_keys[at] = tested;
            }
        }
        // 5 and 6: `shuffled`'s coalesce over its merge, and the merge.
        let shuffle_coalesced = match as_node_ref(sides[at]) {
            NodeRef::CoalesceAllBatches(coalesce) => merged_input(coalesce.input.as_ref())
                .is_some_and(|input| batches(input) == BatchLayout::SingleBatch),
            _ => false,
        };
        if shuffle_coalesced {
            (sides[at], taken[at]) = (sides[at].children()[0], taken[at] + 1);
        }
        let shuffle_merged = merged_input(sides[at]).is_some();
        if let Some(input) = merged_input(sides[at]) {
            (sides[at], taken[at]) = (input, taken[at] + 1);
        }
        shuffles[at] = Some(Shuffle {
            keys: emit.hash_keys.clone(),
            lanes: lanes(emit),
            coalesced: shuffle_coalesced,
            merged: shuffle_merged,
        });
    }
    Unwired {
        sides,
        taken,
        fields: JoinWiring {
            join_type: join.join_type,
            keys: join.keys.clone(),
            residual: (join.filter.clone()).map(|filter| (filter, join.filter_columns.clone())),
            null_equals_null: join.null_equals_null,
            projection: join.projection.clone(),
        },
        coalesced,
        merged,
        null_keys,
        shuffles,
    }
}

/// The input of a `GpuMergePartitions` that [`merged`] would make again: one over more than
/// one lane.
fn merged_input(node: &dyn GpuNode) -> Option<&dyn GpuNode> {
    match as_node_ref(node) {
        NodeRef::MergePartitions(merge) if lanes(merge.input.as_ref()) > 1 => {
            Some(merge.input.as_ref())
        }
        _ => None,
    }
}

/// The keys `node` tests where it is the filter [`drop_null_keys_below_shuffle`] makes for
/// `keys` over its input: no projection, and that predicate exactly.
fn null_key_filter(node: &dyn GpuNode, keys: &[u32]) -> Option<Vec<u32>> {
    let NodeRef::Filter(filter) = as_node_ref(node) else {
        return None;
    };
    let (predicate, tested) = null_key_predicate(filter.input.as_ref(), keys)?;
    (filter.projection.is_none() && filter.predicate == predicate).then_some(tested)
}
