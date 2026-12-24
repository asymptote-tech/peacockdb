//! What a build's key holds, read from a resident batch by `peacock_key_summary`: the call
//! reduces the column on the device and returns the range, the NULL count and at most
//! [`KEY_VALUES_LIMIT`] values.

use datafusion::arrow::datatypes::DataType;

use peacockdb_ffi::raw::{PeacockKeySummary, peacock_key_summary};

use super::last_error;
use crate::executor::{
    AbiCall, AbiCalls, AbiTarget, Batch, GpuBackend, GpuBatch, KEY_VALUES_LIMIT, KeyReader,
    KeySummary, key_type_has_summary, node_timing_on,
};
use crate::wire::AbiSymbol;

impl KeyReader for GpuBackend {
    fn read_key(
        batch: &GpuBatch,
        column: usize,
        declared: &DataType,
    ) -> Result<(Option<KeySummary>, AbiCalls), String> {
        let calls = AbiCalls::armed(node_timing_on());
        if !key_type_has_summary(declared) {
            return Ok((None, calls));
        }
        by_call(batch, column, declared, calls)
    }
}

/// `peacock_key_summary` over the batch's handle, its answer read by `declared`.
fn by_call(
    batch: &GpuBatch,
    column: usize,
    declared: &DataType,
    mut calls: AbiCalls,
) -> Result<(Option<KeySummary>, AbiCalls), String> {
    let mut answer = PeacockKeySummary::default();
    let mut words = [0u64; 2 * KEY_VALUES_LIMIT];
    let rc = unsafe {
        peacock_key_summary(
            batch.executor(),
            batch.handle(),
            column as u64,
            KEY_VALUES_LIMIT as u64,
            words.as_mut_ptr(),
            &mut answer,
        )
    };
    if rc != 0 {
        return Err(format!(
            "key_summary({}, column {column}): {}",
            batch.handle(),
            last_error(batch.executor())
        ));
    }
    let summary = summary_of(&answer, &words, declared)?;
    calls.record(AbiCall {
        seq: batch.producer(),
        target: AbiTarget::Bare(AbiSymbol::KeySummary),
        call_index: 0,
        in_rows: batch.num_rows() as u64,
        in_bytes: batch.byte_size() as u64,
        out_rows: answer.values_written,
        out_bytes: (answer.values_written + 2) * answer.value_bytes as u64,
    });
    Ok((Some(summary), calls))
}

/// The device's answer as a [`KeySummary`]. A value is 16 bytes for a decimal, else 8, which is
/// the column's own extended to 64 bits: a `UInt64` reads its bits unsigned, every other type
/// signed.
fn summary_of(
    answer: &PeacockKeySummary,
    words: &[u64],
    declared: &DataType,
) -> Result<KeySummary, String> {
    let width = match declared {
        DataType::Decimal128(_, _) => 16,
        _ => 8,
    };
    if answer.value_bytes != width {
        return Err(format!(
            "key_summary answered {}-byte values for a {declared} key, which is read at {width}",
            answer.value_bytes
        ));
    }
    let read = |value: &[u64]| -> i128 {
        match declared {
            DataType::Decimal128(_, _) => ((value[1] as i64 as i128) << 64) | value[0] as i128,
            DataType::UInt64 => value[0] as i128,
            _ => value[0] as i64 as i128,
        }
    };
    let step = (width / 8) as usize;
    let range = answer.has_range != 0;
    let values = match answer.distinct_count as usize {
        n if n > KEY_VALUES_LIMIT => None,
        n if n == answer.values_written as usize => {
            let mut values: Vec<i128> = words[..n * step].chunks(step).map(read).collect();
            values.sort_unstable();
            Some(values)
        }
        n => {
            return Err(format!(
                "key_summary counted {n} distinct values and wrote {}",
                answer.values_written
            ));
        }
    };
    Ok(KeySummary {
        data_type: declared.clone(),
        min: range.then(|| read(&answer.min)),
        max: range.then(|| read(&answer.max)),
        values,
        null: answer.null_count > 0,
    })
}
