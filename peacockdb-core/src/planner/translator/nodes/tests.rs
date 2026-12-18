//! The head of a hash join holds the schema the wiring derives to DataFusion's.

use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};
use datafusion::common::JoinType;

use super::agreed;
use crate::plan::PlanError;

fn schema(fields: &[(&str, DataType, bool)]) -> ArrowSchema {
    ArrowSchema::new(
        fields
            .iter()
            .map(|(name, ty, nullable)| Field::new(*name, ty.clone(), *nullable))
            .collect::<Vec<_>>(),
    )
}

fn declared() -> ArrowSchema {
    schema(&[("k", DataType::Int64, false), ("v", DataType::Utf8, true)])
}

#[test]
fn a_derived_schema_equal_to_datafusions_is_accepted() {
    assert_eq!(
        agreed("HashJoinExec", JoinType::Left, &declared(), &declared()),
        Ok(())
    );
}

#[test]
fn a_field_whose_nullability_differs_refuses_the_join() {
    let derived = schema(&[("k", DataType::Int64, true), ("v", DataType::Utf8, true)]);
    let Err(PlanError::Invalid(message)) =
        agreed("HashJoinExec", JoinType::Left, &derived, &declared())
    else {
        panic!("a nullable key against DataFusion's non-null one is refused");
    };
    assert!(
        message.starts_with("HashJoinExec: the Left join's derived schema"),
        "{message}"
    );
}

#[test]
fn a_field_named_or_typed_otherwise_refuses_the_join() {
    for derived in [
        schema(&[("key", DataType::Int64, false), ("v", DataType::Utf8, true)]),
        schema(&[("k", DataType::Int32, false), ("v", DataType::Utf8, true)]),
    ] {
        assert!(
            agreed("HashJoinExec", JoinType::Inner, &derived, &declared()).is_err(),
            "{derived}"
        );
    }
}

#[test]
fn a_derived_schema_one_field_short_refuses_the_join() {
    let derived = schema(&[("k", DataType::Int64, false)]);
    assert!(agreed("HashJoinExec", JoinType::LeftSemi, &derived, &declared()).is_err());
}
