//! A row's width as Arrow lays it out (`cost.py`, `row_width`), and C_out: the bytes the joins of
//! a tree emit, each rounded as the engine rounds.

use datafusion::arrow::datatypes::{DataType, FieldRef};

use crate::optimizer::{Column, Estimator, whole};
use crate::plan::{GpuNode, NodeRef, PlanError, as_node_ref};

pub(crate) fn row_width(fields: &[FieldRef], columns: &[Column]) -> Result<f64, PlanError> {
    let mut width = 0.0;
    for (field, column) in fields.iter().zip(columns) {
        width += 1.0 / 8.0 + fixed_bytes(field.data_type())?;
        let length = column.figures.as_ref().and_then(|f| f.mean_length);
        if let Some(length) = length {
            width += length * (1.0 - column.null_share);
        }
    }
    Ok(width)
}

/// Bytes per value by Arrow type, as `common.rs::type_structural_size` has them (#301); a
/// string's or binary's is its offset.
fn fixed_bytes(data_type: &DataType) -> Result<f64, PlanError> {
    Ok(match data_type {
        DataType::Boolean => 1.0 / 8.0,
        DataType::Int8 | DataType::UInt8 => 1.0,
        DataType::Int16 | DataType::UInt16 => 2.0,
        DataType::Int32 | DataType::UInt32 | DataType::Float32 | DataType::Date32 => 4.0,
        DataType::Int64
        | DataType::UInt64
        | DataType::Float64
        | DataType::Date64
        | DataType::Timestamp(..) => 8.0,
        DataType::Utf8 | DataType::Binary => 4.0,
        DataType::LargeUtf8 | DataType::LargeBinary => 8.0,
        DataType::Decimal128(..) => 16.0,
        DataType::Decimal256(..) => 32.0,
        other => {
            return Err(PlanError::Unsupported(format!(
                "a column of {other}: the estimate has no width for it"
            )));
        }
    })
}

/// Each hash, nested-loop and cross join of `tree`, by its preorder place, with its output's
/// fields: what C_out prices.
pub(crate) fn joins_of(tree: &dyn GpuNode) -> Vec<(usize, Vec<FieldRef>)> {
    let mut nodes = Vec::new();
    preorder(tree, &mut nodes);
    let joins = nodes.into_iter().enumerate().filter(|(_, node)| {
        matches!(
            as_node_ref(*node),
            NodeRef::Join(_) | NodeRef::NestedLoopJoin(_) | NodeRef::CrossJoin(_)
        )
    });
    joins
        .map(|(at, node)| {
            let fields = node.kind().schema().map(|s| s.fields.fields().to_vec());
            (at, fields.unwrap_or_default())
        })
        .collect()
}

pub(crate) fn join_bytes(estimator: &Estimator) -> Result<u64, PlanError> {
    let mut bytes = 0;
    for (at, fields) in &estimator.joins {
        let here = estimator.at(*at);
        let width = row_width(fields, &here.columns)?;
        bytes += whole(whole(here.rows) * width) as u64;
    }
    Ok(bytes)
}

fn preorder<'t>(node: &'t dyn GpuNode, into: &mut Vec<&'t dyn GpuNode>) {
    into.push(node);
    for child in node.children() {
        preorder(child, into);
    }
}
