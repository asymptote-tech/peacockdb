//! `NullCountParquet` is parquet's own `FileFormat` with one change: a column whose footer
//! leaves a chunk's NULL count unrecorded gets an absent count in the file statistics.
//! parquet 54.2.1 reads such a count as zero (#323), and DataFusion's `AggregateStatistics`
//! would then answer `count(c)` as the row count.

use std::any::Any;
use std::sync::Arc;

use async_trait::async_trait;
use datafusion::arrow::datatypes::{Schema, SchemaRef};
use datafusion::common::stats::Precision;
use datafusion::datasource::file_format::file_compression_type::FileCompressionType;
use datafusion::datasource::file_format::{FileFormat, FilePushdownSupport};
use datafusion::datasource::physical_plan::{FileScanConfig, FileSinkConfig};
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::context::SessionState;
use datafusion::logical_expr::Expr;
use datafusion::physical_expr::{LexRequirement, PhysicalExpr};
use datafusion::physical_plan::{ExecutionPlan, Statistics};
use object_store::{ObjectMeta, ObjectStore};

use super::NullCountParquet;
use super::parquet_nulls::read_footer;

#[async_trait]
impl FileFormat for NullCountParquet {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn get_ext(&self) -> String {
        self.0.get_ext()
    }

    fn get_ext_with_compression(&self, compression: &FileCompressionType) -> Result<String> {
        self.0.get_ext_with_compression(compression)
    }

    async fn infer_schema(
        &self,
        state: &SessionState,
        store: &Arc<dyn ObjectStore>,
        objects: &[ObjectMeta],
    ) -> Result<SchemaRef> {
        self.0.infer_schema(state, store, objects).await
    }

    async fn infer_stats(
        &self,
        state: &SessionState,
        store: &Arc<dyn ObjectStore>,
        table_schema: SchemaRef,
        object: &ObjectMeta,
    ) -> Result<Statistics> {
        let mut statistics = self
            .0
            .infer_stats(state, store, Arc::clone(&table_schema), object)
            .await?;
        // A '/'-rooted local store, as the planner's other footer readers assume.
        let footer = read_footer(&format!("/{}", object.location))
            .map_err(|e| DataFusionError::External(Box::new(e)))?;
        for (field, column) in table_schema
            .fields()
            .iter()
            .zip(statistics.column_statistics.iter_mut())
        {
            if let Some(leaf) = footer.leaf(field.name()) {
                if !footer.null_count_recorded_in_every_group(leaf) {
                    column.null_count = Precision::Absent;
                }
            }
        }
        Ok(statistics)
    }

    async fn create_physical_plan(
        &self,
        state: &SessionState,
        conf: FileScanConfig,
        filters: Option<&Arc<dyn PhysicalExpr>>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        self.0.create_physical_plan(state, conf, filters).await
    }

    async fn create_writer_physical_plan(
        &self,
        input: Arc<dyn ExecutionPlan>,
        state: &SessionState,
        conf: FileSinkConfig,
        order_requirements: Option<LexRequirement>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        self.0
            .create_writer_physical_plan(input, state, conf, order_requirements)
            .await
    }

    fn supports_filters_pushdown(
        &self,
        file_schema: &Schema,
        table_schema: &Schema,
        filters: &[&Expr],
    ) -> Result<FilePushdownSupport> {
        self.0
            .supports_filters_pushdown(file_schema, table_schema, filters)
    }
}
