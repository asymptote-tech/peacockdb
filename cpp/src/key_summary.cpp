// What a join's build key holds, read on the device: the range, the NULL count, the distinct
// count and, at the cap or fewer, the distinct values. Rust reads the values by the type its
// plan declares (`PeacockKeySummary` in peacock_gpu.h).

#include "plan_executor.h"

#include <cudf/fixed_point/fixed_point.hpp>
#include <cudf/null_mask.hpp>
#include <cudf/reduction.hpp>
#include <cudf/scalar/scalar.hpp>
#include <cudf/stream_compaction.hpp>
#include <cudf/table/table.hpp>
#include <cudf/table/table_view.hpp>
#include <cudf/utilities/bit.hpp>
#include <cudf/utilities/default_stream.hpp>
#include <cudf/utilities/traits.hpp>
#include <cudf/utilities/type_dispatcher.hpp>

#include <rmm/device_buffer.hpp>

#include <cuda_runtime.h>

#include <cstring>
#include <stdexcept>
#include <string>
#include <type_traits>
#include <utility>
#include <vector>

namespace peacock {
namespace {

template <typename T>
constexpr bool is_read() {
  return cudf::is_integral_not_bool<T>() || cudf::is_timestamp<T>() ||
         std::is_same_v<T, numeric::decimal128>;
}

/// A value as 128 bits: an integer or a timestamp's count extended by its own sign, a
/// decimal's unscaled value as it is.
template <typename Storage>
__int128_t widened(Storage value) {
  if constexpr (cudf::is_timestamp<Storage>())
    return static_cast<__int128_t>(value.time_since_epoch().count());
  else
    return static_cast<__int128_t>(value);
}

void check(cudaError_t err, const char* what) {
  if (err != cudaSuccess)
    throw std::runtime_error(std::string("key_summary: ") + what + ": " + cudaGetErrorString(err));
}

/// `value` into `words` at the summary's width: the low word, and for 16 bytes the high one.
void put(__int128_t value, uint32_t bytes, uint64_t* words) {
  words[0] = static_cast<uint64_t>(value);
  if (bytes == 16) words[1] = static_cast<uint64_t>(value >> 64);
}

struct is_read_fn {
  template <typename T>
  bool operator()() const {
    return is_read<T>();
  }
};

/// `parts` copied into one device buffer, then to `host` by one copy and one wait: the reading's
/// one trip to the host. A pageable copy to the host waits for the stream in any case.
void to_host(std::vector<std::pair<void const*, size_t>> const& parts, std::vector<uint8_t>& host,
             rmm::cuda_stream_view stream) {
  size_t bytes = 0;
  for (auto const& part : parts) bytes += part.second;
  host.resize(bytes);
  if (bytes == 0) return;
  rmm::device_buffer staged(bytes, stream);
  size_t at = 0;
  for (auto const& [data, size] : parts) {
    check(cudaMemcpyAsync(static_cast<uint8_t*>(staged.data()) + at, data, size,
                          cudaMemcpyDeviceToDevice, stream.value()),
          "staging the answer");
    at += size;
  }
  check(cudaMemcpyAsync(host.data(), staged.data(), bytes, cudaMemcpyDeviceToHost, stream.value()),
        "copying the answer");
  check(cudaStreamSynchronize(stream.value()), "reading the answer");
}

struct summarize_fn {
  template <typename T>
  KeySummary operator()(cudf::column_view const& column, uint64_t cap, uint64_t* out_values) const {
    if constexpr (!is_read<T>()) {
      throw std::logic_error("key_summary: a type refuse_unread_key passes is read");
    } else {
      using Storage = cudf::device_storage_type_t<T>;
      auto stream = cudf::get_default_stream();
      KeySummary out;
      out.rows = static_cast<uint64_t>(column.size());
      out.null_count = static_cast<uint64_t>(column.null_count());
      out.value_bytes = sizeof(Storage) == 16 ? 16 : 8;
      // A column of no non-NULL row has no range and no value: nothing is launched for it.
      if (column.null_count() == column.size()) return out;
      // Waits for the stream inside cuDF: the count comes back to the host.
      out.distinct_count = static_cast<uint64_t>(cudf::distinct_count(
          column, cudf::null_policy::EXCLUDE, cudf::nan_policy::NAN_IS_VALID, stream));
      std::vector<uint8_t> host;
      out.has_range = 1;
      if (out.distinct_count > cap) {
        // The two scalars stay on the device until the one copy.
        auto [low, high] = cudf::minmax(column, stream);
        to_host({{static_cast<cudf::scalar_type_t<T>&>(*low).data(), sizeof(Storage)},
                 {static_cast<cudf::scalar_type_t<T>&>(*high).data(), sizeof(Storage)}},
                host, stream);
        Storage edges[2];
        std::memcpy(edges, host.data(), sizeof(edges));
        put(widened(edges[0]), out.value_bytes, out.min);
        put(widened(edges[1]), out.value_bytes, out.max);
        return out;
      }
      // NULLs are kept as one row and skipped by the mask, so no drop_nulls runs before.
      auto distinct =
          cudf::distinct(cudf::table_view{{column}}, {0}, cudf::duplicate_keep_option::KEEP_ANY,
                         cudf::null_equality::EQUAL, cudf::nan_equality::ALL_EQUAL, stream);
      auto values = distinct->view().column(0);
      const auto rows = static_cast<size_t>(values.size());
      const size_t mask_bytes =
          values.nullable() ? cudf::bitmask_allocation_size_bytes(values.size()) : 0;
      to_host({{values.data<Storage>(), rows * sizeof(Storage)}, {values.null_mask(), mask_bytes}},
              host, stream);
      auto const* mask =
          reinterpret_cast<cudf::bitmask_type const*>(host.data() + rows * sizeof(Storage));
      const uint64_t words = out.value_bytes / 8;
      __int128_t least = 0, greatest = 0;
      for (size_t row = 0; row < rows; ++row) {
        if (mask_bytes != 0 && !cudf::bit_is_set(mask, static_cast<cudf::size_type>(row))) continue;
        Storage stored;
        std::memcpy(&stored, host.data() + row * sizeof(Storage), sizeof(Storage));
        const __int128_t value = widened(stored);
        if (out.values_written == cap)
          throw std::runtime_error("key_summary: more values than the distinct count");
        if (out.values_written == 0 || value < least) least = value;
        if (out.values_written == 0 || value > greatest) greatest = value;
        put(value, out.value_bytes, out_values + out.values_written * words);
        ++out.values_written;
      }
      if (out.values_written != out.distinct_count)
        throw std::runtime_error("key_summary: " + std::to_string(out.values_written) +
                                 " values for a distinct count of " +
                                 std::to_string(out.distinct_count));
      put(least, out.value_bytes, out.min);
      put(greatest, out.value_bytes, out.max);
      return out;
    }
  }
};

}  // namespace

void refuse_unread_key(cudf::column_view const& column) {
  if (!cudf::type_dispatcher(column.type(), is_read_fn{}))
    throw std::runtime_error("key_summary: a " + cudf::type_to_name(column.type()) +
                             " column has no summary; a key is an integer, a timestamp or "
                             "DECIMAL128");
}

KeySummary summarize_key(cudf::column_view const& column, uint64_t cap, uint64_t* out_values) {
  return cudf::type_dispatcher(column.type(), summarize_fn{}, column, cap, out_values);
}

}  // namespace peacock
