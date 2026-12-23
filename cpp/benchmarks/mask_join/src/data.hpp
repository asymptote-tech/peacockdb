// Synthetic tables, generated on the device from a counter hash so a run is reproducible.
#pragma once

#include "options.hpp"

#include <cudf/column/column.hpp>
#include <cudf/table/table.hpp>
#include <rmm/cuda_stream_view.hpp>

#include <cstdint>
#include <memory>

namespace mask_bench {

// Column 0 is the key, 0..rows-1, unique; columns 1 and 2 are int64 payload below 2^20.
std::unique_ptr<cudf::table> make_build(std::int32_t rows, rmm::cuda_stream_view stream);

// INT64 uniform over 0..build_rows-1: every probe row matches exactly one build row.
std::unique_ptr<cudf::column> make_probe_key(std::int32_t rows, std::int32_t build_rows,
                                             rmm::cuda_stream_view stream);

// int64, int64, float64, float64, int32 and, with Strings::On, a string of 10 to 25
// characters last. The int64 columns are below 2^20, so a sum over 2^31 rows cannot overflow.
std::unique_ptr<cudf::table> make_probe_payload(std::int32_t rows, Strings strings,
                                                rmm::cuda_stream_view stream);

// FLOAT32 uniform over [0, 1), independent of every other column.
std::unique_ptr<cudf::column> make_uniform(std::int32_t rows, rmm::cuda_stream_view stream);

}  // namespace mask_bench
