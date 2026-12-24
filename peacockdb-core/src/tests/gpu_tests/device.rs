//! One session over one operator, and the two moves a batch makes across it.

use std::ffi::c_void;
use std::sync::Arc;

use datafusion::arrow::array::{Array, ArrayRef, StructArray};
use datafusion::arrow::compute::{cast, concat_batches};
use datafusion::arrow::datatypes::{DataType, Field, Schema, TimeUnit};
use datafusion::arrow::ffi::{FFI_ArrowArray, FFI_ArrowSchema, to_ffi};
use datafusion::arrow::ipc::reader::StreamReader;
use datafusion::arrow::record_batch::RecordBatch;
use peacockdb_ffi::raw::{
    PeacockExecutor, peacock_executor_begin_plan, peacock_executor_create,
    peacock_executor_destroy, peacock_executor_end_plan, peacock_handle_from_arrow,
    peacock_last_error, peacock_result_free, peacock_result_from_handle,
};

use crate::common::declared_precisions;
use crate::executor::{BackendError, Batch, CpuBatch, GpuBatch, GpuContext, RowRange};
use crate::plan::GpuNode;
use crate::test_support::{DeviceSchema, GPU_BUDGET};
use crate::wire::attach_recipes;

/// One session over one operator: `attach_recipes` over the node, its bytes handed to
/// `begin_plan`, and the context `GpuBackend::executors_for` reads. Batches go up through
/// [`Device::upload`] and come back through [`Device::fetch`], so a test never writes a
/// file and the scan is never in the path of an operator it is not testing.
pub(crate) struct Device {
    ctx: GpuContext,
}

impl Device {
    pub(crate) fn open(node: &dyn GpuNode) -> Self {
        Self::with_join_scratch(node, crate::wire::DEFAULT_CHUNK_BYTES)
    }

    /// `open` with every join's pairs held to `bytes` a call, where `open` takes the 1 GiB
    /// default: what a case about chunking the pairs needs.
    pub(crate) fn with_join_scratch(node: &dyn GpuNode, bytes: u64) -> Self {
        let recipes = attach_recipes(node, bytes).expect("every node's payload is writable");
        let mut executor: *mut PeacockExecutor = std::ptr::null_mut();
        assert_eq!(
            unsafe { peacock_executor_create(GPU_BUDGET as u64, &mut executor) },
            0,
            "executor_create"
        );
        let bytes = recipes.bytes();
        let mut nodes = 0u64;
        let rc = unsafe {
            peacock_executor_begin_plan(executor, bytes.as_ptr(), bytes.len() as u64, &mut nodes)
        };
        assert_eq!(rc, 0, "begin_plan: {}", error_of(executor));
        assert_eq!(nodes as usize, recipes.wire_nodes());
        Self {
            ctx: GpuContext { executor, recipes },
        }
    }

    pub(crate) fn ctx(&self) -> &GpuContext {
        &self.ctx
    }

    /// The batch as the device's table, priced exactly as `CpuBatch` prices the same rows,
    /// so an accumulator's byte threshold trips at the same arrival on both sides.
    pub(crate) fn upload(&self, batch: &RecordBatch) -> GpuBatch {
        let columns: Vec<(Arc<Field>, ArrayRef)> = batch
            .schema()
            .fields()
            .iter()
            .cloned()
            .zip(batch.columns().iter().cloned())
            .collect();
        let table = StructArray::from(columns);
        let (array, schema) = to_ffi(&table.to_data()).expect("arrow exports its own array");
        let mut handle = 0u64;
        let rc = unsafe {
            peacock_handle_from_arrow(
                self.ctx.executor,
                &schema as *const FFI_ArrowSchema as *const c_void,
                &array as *const FFI_ArrowArray as *const c_void,
                &mut handle,
            )
        };
        assert_eq!(rc, 0, "upload: {}", error_of(self.ctx.executor));
        let bytes = CpuBatch::new(batch.clone()).byte_size();
        // An uploaded table is no call's output, so it carries seq 0 — what the session
        // answers for a handle it never produced. Nothing here measures, so no journal
        // entry ever names it.
        GpuBatch::new(self.ctx.executor, handle, 0, batch.num_rows(), bytes)
    }

    /// [`Device::upload`] with each `Date64` column cast to `Timestamp(Millisecond, None)`.
    /// cuDF's Arrow import has no `DATE64`, and the device holds a `Date64` as milliseconds.
    pub(crate) fn upload_as_held(&self, batch: &RecordBatch) -> GpuBatch {
        let held = DataType::Timestamp(TimeUnit::Millisecond, None);
        let (fields, columns): (Vec<Field>, Vec<ArrayRef>) = batch
            .schema()
            .fields()
            .iter()
            .zip(batch.columns())
            .map(|(field, column)| match field.data_type() {
                DataType::Date64 => (
                    field.as_ref().clone().with_data_type(held.clone()),
                    cast(column, &held).expect("a Date64 casts to milliseconds"),
                ),
                _ => (field.as_ref().clone(), column.clone()),
            })
            .unzip();
        let batch = RecordBatch::try_new(Arc::new(Schema::new(fields)), columns)
            .expect("the same columns under the types they were cast to");
        self.upload(&batch)
    }

    /// What the device exported, under the schema it exported it with — never the one the
    /// node declared, so a type the device changed reaches the comparator as itself. The
    /// export is told `declared`'s decimal precisions, as the sink tells it, and its
    /// refusal comes back as the sink's would; `None` there declares nothing, as the walk's
    /// intermediates do. `Ok(None)` is the device shipping nothing: a range naming no rows
    /// of a non-empty table.
    pub(crate) fn fetch(
        &self,
        batch: GpuBatch,
        rows: RowRange,
        declared: Option<&Schema>,
    ) -> Result<Option<RecordBatch>, BackendError> {
        let precisions = declared.map(declared_precisions).unwrap_or_default();
        let mut ipc: *mut u8 = std::ptr::null_mut();
        let mut len = 0u64;
        let rc = unsafe {
            peacock_result_from_handle(
                self.ctx.executor,
                batch.handle(),
                rows.offset,
                rows.length,
                precisions.as_ptr(),
                precisions.len() as u64,
                &mut ipc,
                &mut len,
            )
        };
        if rc != 0 {
            return Err(BackendError::new(format!(
                "fetch: {}",
                error_of(self.ctx.executor)
            )));
        }
        if len == 0 {
            return Ok(None);
        }
        let bytes = unsafe { std::slice::from_raw_parts(ipc, len as usize) };
        let reader =
            StreamReader::try_new(std::io::Cursor::new(bytes), None).expect("an IPC stream");
        // Off the reader rather than the first batch: a zero-row table is a stream that
        // may carry its schema and no batch at all.
        let schema = reader.schema();
        let batches: Vec<RecordBatch> = reader.collect::<Result<_, _>>().expect("every batch");
        unsafe { peacock_result_free(ipc) };
        Ok(Some(concat_batches(&schema, &batches).expect("one table")))
    }
}

impl Device {
    /// What the device holds at the batch's handle, rows left where they are: the
    /// declaration is not told, so a decimal reads at its scale and no precision.
    pub(crate) fn schema_of(&self, batch: &GpuBatch) -> DeviceSchema {
        crate::test_support::schema_of(batch)
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            peacock_executor_end_plan(self.ctx.executor);
            peacock_executor_destroy(self.ctx.executor);
        }
    }
}

pub(crate) fn error_of(executor: *mut PeacockExecutor) -> String {
    let message = unsafe { peacock_last_error(executor) };
    if message.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(message) }
        .to_string_lossy()
        .into_owned()
}
