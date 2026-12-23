#include "variants.hpp"

#include <cudf/aggregation.hpp>
#include <cudf/copying.hpp>
#include <cudf/reduction.hpp>
#include <cudf/scalar/scalar.hpp>
#include <cudf/stream_compaction.hpp>
#include <cudf/transform.hpp>
#include <cudf/utilities/span.hpp>

#include <numeric>
#include <vector>

namespace mask_bench {
namespace {

cudf::table_view payload_of(cudf::table_view probe) {
  std::vector<cudf::size_type> cols(probe.num_columns() - 1);
  std::iota(cols.begin(), cols.end(), 1);
  return probe.select(cols);
}

Joined probe_and_gather(cudf::column_view key, cudf::table_view payload,
                        cudf::hash_join const& join, cudf::table_view build_payload,
                        rmm::cuda_stream_view stream) {
  auto [probe_rows, build_rows] = join.inner_join(cudf::table_view{{key}}, {}, stream);
  auto probe_map = cudf::column_view(cudf::device_span<cudf::size_type const>(*probe_rows));
  auto build_map = cudf::column_view(cudf::device_span<cudf::size_type const>(*build_rows));
  auto const unchecked = cudf::out_of_bounds_policy::DONT_CHECK;
  return Joined{cudf::gather(payload, probe_map, unchecked, stream),
                cudf::gather(build_payload, build_map, unchecked, stream)};
}

Joined after_copy(cudf::table_view probe, cudf::column_view keep, cudf::hash_join const& join,
                  cudf::table_view build_payload, rmm::cuda_stream_view stream) {
  auto kept = cudf::apply_boolean_mask(probe, keep, stream);
  return probe_and_gather(kept->get_column(0).view(), payload_of(kept->view()), join, build_payload,
                          stream);
}

// The key's data is shared, not copied: only its validity changes.
Joined after_mask(cudf::table_view probe, cudf::column_view keep, cudf::hash_join const& join,
                  cudf::table_view build_payload, rmm::cuda_stream_view stream) {
  auto [mask, nulls] = cudf::bools_to_mask(keep, stream);
  cudf::column_view key = probe.column(0);
  cudf::column_view masked(key.type(), key.size(), key.head(),
                           static_cast<cudf::bitmask_type const*>(mask->data()), nulls);
  return probe_and_gather(masked, payload_of(probe), join, build_payload, stream);
}

std::int64_t sum(cudf::column_view col, rmm::cuda_stream_view stream) {
  auto agg = cudf::make_sum_aggregation<cudf::reduce_aggregation>();
  auto s = cudf::reduce(col, *agg, cudf::data_type{cudf::type_id::INT64}, stream);
  return static_cast<cudf::numeric_scalar<std::int64_t> const&>(*s).value(stream);
}

}  // namespace

// Both variants probe a nullable table, as the engine's two-argument constructor builds it.
std::unique_ptr<cudf::hash_join> make_join(Variant, cudf::table_view build_keys,
                                           rmm::cuda_stream_view stream) {
  return std::make_unique<cudf::hash_join>(build_keys, cudf::nullable_join::YES,
                                           cudf::null_equality::UNEQUAL, stream);
}

Joined run_step(Variant v, cudf::table_view probe, cudf::column_view keep,
                cudf::hash_join const& join, cudf::table_view build_payload,
                rmm::cuda_stream_view stream) {
  switch (v) {
    case Variant::Copy:
      return after_copy(probe, keep, join, build_payload, stream);
    case Variant::Mask:
      return after_mask(probe, keep, join, build_payload, stream);
  }
  __builtin_unreachable();
}

Checksum checksum(Joined const& j, rmm::cuda_stream_view stream) {
  return Checksum{j.probe_payload->num_rows(), sum(j.probe_payload->get_column(0).view(), stream),
                  sum(j.build_payload->get_column(0).view(), stream)};
}

}  // namespace mask_bench
