// The two ways to drop probe rows before a hash join, as one timed step each: drop, probe,
// gather the payloads by the join's index maps.
#pragma once

#include "report.hpp"

#include <cudf/column/column_view.hpp>
#include <cudf/join.hpp>
#include <cudf/table/table.hpp>
#include <cudf/table/table_view.hpp>
#include <rmm/cuda_stream_view.hpp>

#include <cstdint>
#include <memory>

namespace mask_bench {

// Copy filters without nulls; Mask probes with null keys that must match nothing.
std::unique_ptr<cudf::hash_join> make_join(Variant v, cudf::table_view build_keys,
                                           rmm::cuda_stream_view stream);

struct Joined {
  std::unique_ptr<cudf::table> probe_payload;
  std::unique_ptr<cudf::table> build_payload;
};

// `probe` is key then payload; `keep` is BOOL8 without nulls over its rows.
Joined run_step(Variant v, cudf::table_view probe, cudf::column_view keep,
                cudf::hash_join const& join, cudf::table_view build_payload,
                rmm::cuda_stream_view stream);

struct Checksum {
  std::int64_t rows;
  std::int64_t probe_sum;  // the probe's first payload column
  std::int64_t build_sum;  // the build's first payload column
  bool operator==(Checksum const&) const = default;
};

Checksum checksum(Joined const& j, rmm::cuda_stream_view stream);

}  // namespace mask_bench
