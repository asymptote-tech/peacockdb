// Before a device hash join: filter the probe side with a copy, or keep every row and null
// the dropped rows' keys so they match nothing? One timed step per variant and point.
#include "data.hpp"
#include "options.hpp"
#include "report.hpp"
#include "variants.hpp"

#include <cudf/binaryop.hpp>
#include <cudf/scalar/scalar.hpp>
#include <cudf/utilities/default_stream.hpp>
#include <rmm/mr/device/cuda_memory_resource.hpp>
#include <rmm/mr/device/per_device_resource.hpp>
#include <rmm/mr/device/pool_memory_resource.hpp>
#include <rmm/mr/device/statistics_resource_adaptor.hpp>

#include <cuda_runtime.h>

#include <algorithm>
#include <chrono>
#include <cstdio>
#include <exception>
#include <map>
#include <optional>
#include <stdexcept>
#include <variant>

namespace mask_bench {
namespace {

using Pool = rmm::mr::pool_memory_resource<rmm::mr::cuda_memory_resource>;
using Stats = rmm::mr::statistics_resource_adaptor<Pool>;

// The adaptor sits above the pool so it counts what the step asked for, not what the pool
// holds. Function-local statics: rmm keeps a non-owning pointer to the current resource.
Stats& install_pool(std::size_t bytes) {
  std::size_t free = 0, total = 0;
  CUDF_CUDA_TRY(cudaMemGetInfo(&free, &total));
  if (bytes > free) {
    char m[160];
    std::snprintf(m, sizeof m, "a pool of %.1f GiB does not fit the %.1f GiB free: pass --pool-gib",
                  bytes / 1073741824.0, free / 1073741824.0);
    throw std::runtime_error(m);
  }
  static rmm::mr::cuda_memory_resource cuda;
  static Pool pool{&cuda, bytes, bytes};
  static Stats stats{&pool};
  rmm::mr::set_current_device_resource(&stats);
  return stats;
}

template <typename F>
double timed_ms(rmm::cuda_stream_view stream, F&& f) {
  stream.synchronize();
  auto t0 = std::chrono::steady_clock::now();
  f();
  stream.synchronize();
  return std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
}

struct Inputs {
  cudf::table_view probe;
  cudf::column_view keep;
  cudf::table_view build_payload;
};

// The first run of the point's first variant sets `reference`; every later run must equal it.
Row measure(Variant v, Row row, Inputs const& in, cudf::hash_join const& join, Options const& o,
            Stats& stats, std::optional<Checksum>& reference, rmm::cuda_stream_view stream) {
  std::vector<double> ms;
  for (int r = 0; r < o.warmup + o.reps; ++r) {
    stream.synchronize();
    row.resident_bytes = static_cast<std::size_t>(stats.get_bytes_counter().value);
    stats.push_counters();
    Joined j;
    double t = timed_ms(
        stream, [&] { j = run_step(v, in.probe, in.keep, join, in.build_payload, stream); });
    auto [bytes, allocations] = stats.pop_counters();
    row.step_peak_bytes = std::max(row.step_peak_bytes, static_cast<std::size_t>(bytes.peak));
    Checksum c = checksum(j, stream);
    if (!reference) reference = c;
    if (c != *reference) {
      std::fprintf(stderr,
                   "mask_bench: variants disagree at build %d strings %d selectivity %g: "
                   "rows %lld/%lld probe sum %lld/%lld build sum %lld/%lld\n",
                   row.build_rows, int(row.strings), row.selectivity, (long long)reference->rows,
                   (long long)c.rows, (long long)reference->probe_sum, (long long)c.probe_sum,
                   (long long)reference->build_sum, (long long)c.build_sum);
      std::exit(1);
    }
    row.out_rows = c.rows;
    if (r >= o.warmup) ms.push_back(t);
  }
  row.step = summarize(ms);
  return row;
}

std::unique_ptr<cudf::column> keep_below(cudf::column_view uniform, double s,
                                         rmm::cuda_stream_view stream) {
  cudf::numeric_scalar<float> bound(static_cast<float>(s), true, stream);
  return cudf::binary_operation(uniform, bound, cudf::binary_operator::LESS,
                                cudf::data_type{cudf::type_id::BOOL8}, stream);
}

int run(Options const& o) {
  Stats& stats = install_pool(o.pool_bytes);
  auto stream = cudf::get_default_stream();
  cudaDeviceProp prop{};
  CUDF_CUDA_TRY(cudaGetDeviceProperties(&prop, 0));
  std::fprintf(stderr, "mask_bench on %s, pool %.0f GiB\n", prop.name, o.pool_bytes / 1073741824.0);

  bool any_strings = std::find(o.strings.begin(), o.strings.end(), Strings::On) != o.strings.end();
  auto payload = make_probe_payload(o.probe_rows, any_strings ? Strings::On : Strings::Off, stream);
  auto uniform = make_uniform(o.probe_rows, stream);

  std::printf("%s\n", csv_header().c_str());
  std::vector<Row> rows;
  for (std::int32_t b : o.build_rows) {
    auto build = make_build(b, stream);
    auto probe_key = make_probe_key(o.probe_rows, b, stream);
    std::map<Variant, std::unique_ptr<cudf::hash_join>> joins;
    std::map<Variant, double> hash_build_ms;
    for (Variant v : {Variant::Copy, Variant::Mask}) {
      hash_build_ms[v] =
          timed_ms(stream, [&] { joins[v] = make_join(v, build->select({0}), stream); });
    }
    for (Strings strings : o.strings) {
      std::vector<cudf::column_view> cols{probe_key->view()};
      int payload_cols = strings == Strings::On ? 6 : 5;
      for (int i = 0; i < payload_cols; ++i) cols.push_back(payload->get_column(i).view());
      for (double s : o.selectivities) {
        auto keep = keep_below(uniform->view(), s, stream);
        Inputs in{cudf::table_view{cols}, keep->view(), build->select({1, 2})};
        std::optional<Checksum> reference;
        for (Variant v : {Variant::Copy, Variant::Mask}) {
          Row seed{o.probe_rows, b, strings, s, v, 0, {}, hash_build_ms[v], 0, 0};
          Row r = measure(v, seed, in, *joins[v], o, stats, reference, stream);
          std::printf("%s\n", csv_line(r).c_str());
          std::fflush(stdout);
          rows.push_back(r);
        }
        std::fprintf(stderr, "build %d strings %s selectivity %g: copy %.1f ms, mask %.1f ms\n", b,
                     strings == Strings::On ? "on" : "off", s, rows[rows.size() - 2].step.median_ms,
                     rows.back().step.median_ms);
      }
    }
  }
  std::fprintf(stderr, "%s", summary(rows).c_str());
  return 0;
}

}  // namespace
}  // namespace mask_bench

int main(int argc, char** argv) {
  using namespace mask_bench;
  ParseResult parsed = parse_options({argv + 1, argv + argc});
  if (std::holds_alternative<Help>(parsed)) {
    std::fputs(usage().c_str(), stdout);
    return 0;
  }
  if (auto* e = std::get_if<ParseError>(&parsed)) {
    std::fprintf(stderr, "mask_bench: %s\n", e->message.c_str());
    return 2;
  }
  try {
    return run(std::get<Options>(parsed));
  } catch (std::exception const& e) {
    std::fprintf(stderr, "mask_bench: %s\n", e.what());
    return 1;
  }
}
