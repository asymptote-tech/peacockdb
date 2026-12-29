#include "data.hpp"

#include <cudf/column/column_factories.hpp>
#include <cudf/strings/utilities.hpp>
#include <rmm/device_buffer.hpp>
#include <rmm/exec_policy.hpp>

#include <thrust/for_each.h>
#include <thrust/iterator/counting_iterator.h>
#include <thrust/iterator/transform_iterator.h>
#include <thrust/reduce.h>
#include <thrust/scan.h>
#include <thrust/sequence.h>
#include <thrust/tabulate.h>

#include <vector>

namespace mask_bench {
namespace {

// splitmix64 over (salt, row): each column draws from its own salt.
__device__ std::uint64_t draw(std::uint32_t salt, std::int64_t i) {
  std::uint64_t x = (std::uint64_t{salt} << 40) ^ static_cast<std::uint64_t>(i);
  x += 0x9e3779b97f4a7c15ull;
  x = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9ull;
  x = (x ^ (x >> 27)) * 0x94d049bb133111ebull;
  return x ^ (x >> 31);
}

struct Below {
  std::uint32_t salt;
  std::uint64_t bound;
  __device__ std::int64_t operator()(std::int64_t i) const {
    return static_cast<std::int64_t>(draw(salt, i) % bound);
  }
};

struct UnitDouble {
  std::uint32_t salt;
  __device__ double operator()(std::int64_t i) const { return (draw(salt, i) >> 11) * 0x1p-53; }
};

// 24 bits, so the float is exact and never rounds up to 1.
struct UnitFloat {
  std::uint32_t salt;
  __device__ float operator()(std::int64_t i) const { return (draw(salt, i) >> 40) * 0x1p-24f; }
};

constexpr std::uint32_t kStringSalt = 11;

template <typename O>
struct Length {
  __device__ O operator()(std::int64_t i) const { return O(10 + draw(kStringSalt, i) % 16); }
};

template <typename O>
struct FillChars {
  O const* offsets;
  char* chars;
  __device__ void operator()(std::int64_t i) const {
    std::uint64_t h = draw(kStringSalt + 1, i);
    O begin = offsets[i];
    for (O k = 0; k < offsets[i + 1] - begin; ++k) {
      chars[begin + k] = 'a' + ((h >> (5 * (k % 12))) & 31) % 26;
    }
  }
};

template <typename T, typename F>
std::unique_ptr<cudf::column> tabulated(cudf::type_id type, std::int32_t rows, F f,
                                        rmm::cuda_stream_view stream) {
  auto col =
      cudf::make_numeric_column(cudf::data_type{type}, rows, cudf::mask_state::UNALLOCATED, stream);
  T* data = col->mutable_view().data<T>();
  thrust::tabulate(rmm::exec_policy_nosync(stream), data, data + rows, f);
  return col;
}

template <typename O>
std::unique_ptr<cudf::column> strings_with(cudf::type_id offset_type, std::int32_t rows,
                                           std::int64_t chars_bytes, rmm::cuda_stream_view stream) {
  auto offsets = cudf::make_numeric_column(cudf::data_type{offset_type}, rows + 1,
                                           cudf::mask_state::UNALLOCATED, stream);
  O* o = offsets->mutable_view().data<O>();
  CUDF_CUDA_TRY(cudaMemsetAsync(o, 0, sizeof(O), stream.value()));
  auto lengths =
      thrust::make_transform_iterator(thrust::make_counting_iterator<std::int64_t>(0), Length<O>{});
  thrust::inclusive_scan(rmm::exec_policy_nosync(stream), lengths, lengths + rows, o + 1);
  rmm::device_buffer chars(chars_bytes, stream);
  thrust::for_each_n(rmm::exec_policy_nosync(stream),
                     thrust::make_counting_iterator<std::int64_t>(0), rows,
                     FillChars<O>{o, static_cast<char*>(chars.data())});
  return cudf::make_strings_column(rows, std::move(offsets), std::move(chars), 0,
                                   rmm::device_buffer{});
}

// The offsets are INT32 below cuDF's large-strings threshold and INT64 above it, as cuDF's
// own factories choose.
std::unique_ptr<cudf::column> make_strings(std::int32_t rows, rmm::cuda_stream_view stream) {
  auto lengths = thrust::make_transform_iterator(thrust::make_counting_iterator<std::int64_t>(0),
                                                 Length<std::int64_t>{});
  std::int64_t bytes =
      thrust::reduce(rmm::exec_policy(stream), lengths, lengths + rows, std::int64_t{0});
  if (bytes < cudf::strings::get_offset64_threshold()) {
    return strings_with<std::int32_t>(cudf::type_id::INT32, rows, bytes, stream);
  }
  return strings_with<std::int64_t>(cudf::type_id::INT64, rows, bytes, stream);
}

constexpr std::uint64_t kPayloadBound = 1u << 20;

}  // namespace

std::unique_ptr<cudf::table> make_build(std::int32_t rows, rmm::cuda_stream_view stream) {
  std::vector<std::unique_ptr<cudf::column>> cols;
  cols.push_back(cudf::make_numeric_column(cudf::data_type{cudf::type_id::INT64}, rows,
                                           cudf::mask_state::UNALLOCATED, stream));
  std::int64_t* key = cols.back()->mutable_view().data<std::int64_t>();
  thrust::sequence(rmm::exec_policy_nosync(stream), key, key + rows);
  cols.push_back(
      tabulated<std::int64_t>(cudf::type_id::INT64, rows, Below{1, kPayloadBound}, stream));
  cols.push_back(
      tabulated<std::int64_t>(cudf::type_id::INT64, rows, Below{2, kPayloadBound}, stream));
  return std::make_unique<cudf::table>(std::move(cols));
}

std::unique_ptr<cudf::column> make_probe_key(std::int32_t rows, std::int32_t build_rows,
                                             rmm::cuda_stream_view stream) {
  return tabulated<std::int64_t>(cudf::type_id::INT64, rows,
                                 Below{3, static_cast<std::uint64_t>(build_rows)}, stream);
}

std::unique_ptr<cudf::table> make_probe_payload(std::int32_t rows, Strings strings,
                                                rmm::cuda_stream_view stream) {
  using cudf::type_id;
  std::vector<std::unique_ptr<cudf::column>> cols;
  cols.push_back(tabulated<std::int64_t>(type_id::INT64, rows, Below{4, kPayloadBound}, stream));
  cols.push_back(tabulated<std::int64_t>(type_id::INT64, rows, Below{5, kPayloadBound}, stream));
  cols.push_back(tabulated<double>(type_id::FLOAT64, rows, UnitDouble{6}, stream));
  cols.push_back(tabulated<double>(type_id::FLOAT64, rows, UnitDouble{7}, stream));
  cols.push_back(tabulated<std::int32_t>(type_id::INT32, rows, Below{8, 1'000'000}, stream));
  if (strings == Strings::On) cols.push_back(make_strings(rows, stream));
  return std::make_unique<cudf::table>(std::move(cols));
}

std::unique_ptr<cudf::column> make_uniform(std::int32_t rows, rmm::cuda_stream_view stream) {
  return tabulated<float>(cudf::type_id::FLOAT32, rows, UnitFloat{9}, stream);
}

}  // namespace mask_bench
