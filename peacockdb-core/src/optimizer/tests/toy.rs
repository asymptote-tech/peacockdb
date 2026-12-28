//! Toy datasets for the optimizer's tests: tables written as parquet, counted by `analyze`, and
//! the trees built over them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use datafusion::arrow::array::{ArrayRef, Date32Array, Int64Array, RecordBatch, StringArray};
use datafusion::arrow::datatypes::{DataType, Field, FieldRef, Schema as ArrowSchema};
use datafusion::common::{JoinType, ScalarValue};
use datafusion::parquet::arrow::ArrowWriter;
use datafusion::parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use datafusion::parquet::file::properties::WriterProperties;

use crate::optimizer::{Estimator, Inputs};
use crate::plan::{
    AggregateBody, BinaryOp, Expr, GpuAggregate, GpuCoalesceAllBatches, GpuCrossJoin, GpuEmpty,
    GpuFilter, GpuHashJoin, GpuLoadParquet, GpuNestedLoopJoin, GpuNode, GpuProject, GpuUnload,
    JoinFilterColumn, NamedExpr, PlanError, Schema, UnaryOp,
};
use crate::planner::PlanStatistics;
use crate::stats::{FooterCache, Method, Samples, StatisticsCatalog};

/// A dataset written and counted: its directory, its catalog and a footer cache.
pub(crate) struct Toy {
    pub(crate) dir: PathBuf,
    pub(crate) catalog: StatisticsCatalog,
    pub(crate) footers: FooterCache,
}

/// One table to write: its name, its columns, and the rows to a row group.
pub(crate) type Table = (&'static str, Vec<(&'static str, ArrayRef)>, usize);

pub(crate) fn ints(values: impl IntoIterator<Item = i64>) -> ArrayRef {
    Arc::new(Int64Array::from_iter_values(values)) as ArrayRef
}

pub(crate) fn nullable_ints(values: impl IntoIterator<Item = Option<i64>>) -> ArrayRef {
    Arc::new(Int64Array::from_iter(values)) as ArrayRef
}

pub(crate) fn strings(values: impl IntoIterator<Item = String>) -> ArrayRef {
    Arc::new(StringArray::from_iter_values(values)) as ArrayRef
}

/// Days since 1970-01-01.
pub(crate) fn dates(values: impl IntoIterator<Item = i32>) -> ArrayRef {
    Arc::new(Date32Array::from_iter_values(values)) as ArrayRef
}

/// A fresh directory under the temp dir, named for the test and the process, and numbered so that
/// two calls of one name, which parallel tests may make, never share it.
pub(crate) fn scratch(name: &str) -> PathBuf {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let call = CALLS.fetch_add(1, Ordering::Relaxed);
    let process = std::process::id();
    let dir = std::env::temp_dir().join(format!("estimate_{name}_{process}_{call}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the scratch directory");
    dir
}

pub(crate) fn write_parquet(
    dir: &Path,
    table: &str,
    columns: Vec<(&str, ArrayRef)>,
    per_group: usize,
) {
    let properties = WriterProperties::builder()
        .set_max_row_group_size(per_group)
        .build();
    write_parquet_with(dir, table, columns, properties);
}

pub(crate) fn write_parquet_with(
    dir: &Path,
    table: &str,
    columns: Vec<(&str, ArrayRef)>,
    properties: WriterProperties,
) {
    let fields: Vec<Field> = (columns.iter())
        .map(|(name, array)| Field::new(*name, array.data_type().clone(), true))
        .collect();
    let schema = Arc::new(ArrowSchema::new(fields));
    let arrays = columns.into_iter().map(|(_, array)| array).collect();
    let batch = RecordBatch::try_new(Arc::clone(&schema), arrays).expect("the batch");
    let file = std::fs::File::create(dir.join(format!("{table}.parquet"))).expect("the file");
    let mut writer = ArrowWriter::try_new(file, schema, Some(properties)).expect("a writer");
    writer.write(&batch).expect("the rows");
    writer.close().expect("the footer");
}

impl Toy {
    /// `tables` written as `toy.sf1` and counted exactly, with the sets `composites` names.
    pub(crate) fn new(name: &str, tables: Vec<Table>, composites: &[&str]) -> Toy {
        let dir = scratch(name).join("toy.sf1");
        std::fs::create_dir_all(&dir).expect("the dataset directory");
        for (table, columns, per_group) in tables {
            write_parquet(&dir, table, columns, per_group);
        }
        Toy::counted(dir, composites)
    }

    /// The dataset at `dir`, its files written, counted.
    pub(crate) fn counted(dir: PathBuf, composites: &[&str]) -> Toy {
        let stats = dir.parent().expect("a parent").join("stats");
        std::fs::create_dir_all(&stats).expect("the stats directory");
        let list: String = composites.iter().map(|set| format!("{set}\n")).collect();
        std::fs::write(stats.join("toy.composites"), list).expect("the composite list");
        crate::stats::analyze(&dir, Method::Exact, None, None, None).expect("the count");
        let catalog = StatisticsCatalog::open_beside(&dir).expect("the catalog");
        Toy {
            dir,
            catalog,
            footers: FooterCache::new(),
        }
    }

    pub(crate) fn statistics<'a>(&'a self, samples: Option<&'a Samples>) -> PlanStatistics<'a> {
        PlanStatistics {
            catalog: &self.catalog,
            footers: &self.footers,
            samples,
        }
    }

    pub(crate) fn estimate(&self, tree: &dyn GpuNode) -> Estimator<'_> {
        self.estimate_with(tree, None)
    }

    pub(crate) fn estimate_with<'a>(
        &'a self,
        tree: &dyn GpuNode,
        samples: Option<&'a Samples>,
    ) -> Estimator<'a> {
        self.try_estimate(tree, samples).expect("an estimate")
    }

    pub(crate) fn try_estimate<'a>(
        &'a self,
        tree: &dyn GpuNode,
        samples: Option<&'a Samples>,
    ) -> Result<Estimator<'a>, PlanError> {
        let statistics = self.statistics(samples);
        Estimator::new(tree, Inputs { statistics })
    }

    /// A scan of `columns` of `table`, every row group in one batch of one lane; with no column, a
    /// scan of its rows alone.
    pub(crate) fn scan(&self, table: &str, columns: &[&str]) -> Box<dyn GpuNode> {
        self.scan_of(table, columns, None)
    }

    /// [`Self::scan`] over the row groups `groups` alone.
    pub(crate) fn scan_of(
        &self,
        table: &str,
        columns: &[&str],
        groups: Option<Vec<u32>>,
    ) -> Box<dyn GpuNode> {
        self.scan_mapped(table, columns, |every| vec![vec![groups.unwrap_or(every)]])
    }

    /// [`Self::scan`] with each row group its own batch: several batches on one lane.
    pub(crate) fn scan_per_group(&self, table: &str, columns: &[&str]) -> Box<dyn GpuNode> {
        self.scan_mapped(table, columns, |every| {
            vec![every.into_iter().map(|group| vec![group]).collect()]
        })
    }

    /// A scan whose lanes and batches `mapping` lays out over every row group.
    fn scan_mapped(
        &self,
        table: &str,
        columns: &[&str],
        mapping: impl FnOnce(Vec<u32>) -> Vec<Vec<Vec<u32>>>,
    ) -> Box<dyn GpuNode> {
        let path = self.dir.join(format!("{table}.parquet"));
        let file = std::fs::File::open(&path).expect("the file");
        let file_schema = (ParquetRecordBatchReaderBuilder::try_new(file).expect("a reader"))
            .schema()
            .clone();
        let projection: Vec<usize> = (columns.iter())
            .map(|c| file_schema.index_of(c).expect("a column of the file"))
            .collect();
        let path_text = path.to_str().expect("a UTF-8 path");
        let scan =
            crate::planner::row_group_metadata(path_text, &projection, None).expect("metadata");
        let every: Vec<u32> = scan.groups.iter().map(|g| g.index).collect();
        let schema = match columns.is_empty() {
            true => Schema::rowmarker(),
            false => fields_schema(
                (projection.iter())
                    .map(|&i| Arc::new(file_schema.field(i).clone()))
                    .collect(),
            ),
        };
        Box::new(GpuLoadParquet::new(
            table.to_string(),
            projection.iter().map(|&i| i as u32).collect(),
            mapping(every),
            &scan,
            schema,
            crate::plan::Batching::Off,
        ))
    }
}

pub(crate) fn fields_schema(fields: Vec<FieldRef>) -> Schema {
    Schema::new(Arc::new(ArrowSchema::new(fields)))
}

pub(crate) fn fields_of(node: &dyn GpuNode) -> Vec<FieldRef> {
    node.kind()
        .schema()
        .map_or(Vec::new(), |s| s.fields.fields().iter().cloned().collect())
}

pub(crate) fn col(index: u32, name: &str) -> Expr {
    Expr::column(index, name)
}

pub(crate) fn int(value: i64) -> Expr {
    Expr::Literal(ScalarValue::Int64(Some(value)))
}

pub(crate) fn text(value: &str) -> Expr {
    Expr::Literal(ScalarValue::Utf8(Some(value.to_string())))
}

pub(crate) fn binary(left: Expr, op: BinaryOp, right: Expr) -> Expr {
    Expr::binary(left, op, right, DataType::Boolean)
}

pub(crate) fn arithmetic(left: Expr, op: BinaryOp, right: Expr) -> Expr {
    Expr::binary(left, op, right, DataType::Int64)
}

pub(crate) fn like(inner: Expr, pattern: &str, negated: bool) -> Expr {
    Expr::Like {
        expr: Box::new(inner),
        pattern: Box::new(text(pattern)),
        negated,
        case_insensitive: false,
    }
}

pub(crate) fn is_null(inner: Expr) -> Expr {
    Expr::unary(UnaryOp::IsNull, inner)
}

pub(crate) fn filter(
    input: Box<dyn GpuNode>,
    predicate: Expr,
    projection: Option<Vec<u32>>,
) -> Box<dyn GpuNode> {
    let fields = fields_of(input.as_ref());
    let schema = projected(fields, &projection);
    Box::new(GpuFilter::new(input, predicate, projection, schema))
}

/// `input`'s rows through `exprs`, each named and of the type given.
pub(crate) fn project(
    input: Box<dyn GpuNode>,
    exprs: Vec<(Expr, &str, DataType)>,
) -> Box<dyn GpuNode> {
    let fields = (exprs.iter())
        .map(|(_, name, data_type)| Arc::new(Field::new(*name, data_type.clone(), true)))
        .collect();
    let named = (exprs.into_iter())
        .map(|(expr, name, _)| NamedExpr::new(expr, name))
        .collect();
    Box::new(GpuProject::new(input, named, fields_schema(fields)))
}

pub(crate) fn coalesced(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuCoalesceAllBatches::new(input))
}

/// The fields a join emits before its projection, as `typed` lays its columns out.
fn joined_fields(join_type: JoinType, build: &dyn GpuNode, probe: &dyn GpuNode) -> Vec<FieldRef> {
    let (build, probe) = (fields_of(build), fields_of(probe));
    match join_type {
        JoinType::LeftSemi | JoinType::LeftAnti => build,
        JoinType::LeftMark => {
            let mut fields = build;
            fields.push(Arc::new(Field::new("mark", DataType::Boolean, false)));
            fields
        }
        JoinType::RightSemi | JoinType::RightAnti => probe,
        _ => build.into_iter().chain(probe).collect(),
    }
}

fn projected(fields: Vec<FieldRef>, projection: &Option<Vec<u32>>) -> Schema {
    match projection {
        Some(p) => fields_schema(p.iter().map(|&i| Arc::clone(&fields[i as usize])).collect()),
        None => fields_schema(fields),
    }
}

pub(crate) fn hash_join(
    join_type: JoinType,
    keys: Vec<(u32, u32)>,
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
    projection: Option<Vec<u32>>,
) -> Box<dyn GpuNode> {
    let fields = joined_fields(join_type, build.as_ref(), probe.as_ref());
    let schema = projected(fields, &projection);
    Box::new(GpuHashJoin::new(
        build,
        probe,
        join_type,
        keys,
        None,
        Vec::new(),
        false,
        projection,
        schema,
    ))
}

pub(crate) fn loop_join(
    filter: Expr,
    filter_columns: Vec<JoinFilterColumn>,
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
) -> Box<dyn GpuNode> {
    let fields = joined_fields(JoinType::Inner, build.as_ref(), probe.as_ref());
    Box::new(GpuNestedLoopJoin::new(
        build,
        probe,
        JoinType::Inner,
        filter,
        filter_columns,
        None,
        fields_schema(fields),
    ))
}

pub(crate) fn cross_join(
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
    projection: Option<Vec<u32>>,
) -> Box<dyn GpuNode> {
    let fields = joined_fields(JoinType::Inner, build.as_ref(), probe.as_ref());
    let schema = projected(fields, &projection);
    Box::new(GpuCrossJoin::new(build, probe, projection, schema))
}

/// An aggregate grouping on the input's columns `keys`, with no aggregate call.
pub(crate) fn grouped(input: Box<dyn GpuNode>, keys: &[u32]) -> Box<dyn GpuNode> {
    let fields = fields_of(input.as_ref());
    let group_by = keys
        .iter()
        .map(|&k| col(k, fields[k as usize].name()))
        .collect();
    let kept = keys
        .iter()
        .map(|&k| Arc::clone(&fields[k as usize]))
        .collect();
    let schema = fields_schema(kept);
    let body = AggregateBody {
        group_by,
        grouping_sets: Vec::new(),
        null_exprs: Vec::new(),
        aggs: Vec::new(),
        finalize: None,
    };
    Box::new(GpuAggregate::new(input, body, schema.clone(), schema))
}

pub(crate) fn empty(fields: Vec<FieldRef>) -> Box<dyn GpuNode> {
    Box::new(GpuEmpty::new(fields_schema(fields)))
}

pub(crate) fn unload(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuUnload::new(input, None))
}

/// Within `tolerance` of `expected`, or a message naming both.
pub(crate) fn assert_near(found: f64, expected: f64, tolerance: f64) {
    assert!(
        (found - expected).abs() <= tolerance,
        "{found} is not within {tolerance} of {expected}"
    );
}
