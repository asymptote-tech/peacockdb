#include "report.hpp"

#include <algorithm>
#include <cstdio>
#include <map>
#include <tuple>

namespace mask_bench {
namespace {

char const* word(Strings s) { return s == Strings::On ? "on" : "off"; }
char const* word(Variant v) { return v == Variant::Copy ? "copy" : "mask"; }
double gib(std::size_t bytes) { return bytes / double(std::size_t{1} << 30); }

}  // namespace

Timing summarize(std::vector<double> ms) {
  std::sort(ms.begin(), ms.end());
  std::size_t n = ms.size();
  double median = n % 2 ? ms[n / 2] : (ms[n / 2 - 1] + ms[n / 2]) / 2;
  return {median, ms.front()};
}

std::string csv_header() {
  return "probe_rows,build_rows,strings,selectivity,variant,out_rows,median_ms,min_ms,"
         "hash_build_ms,step_peak_bytes,resident_bytes";
}

std::string csv_line(Row const& r) {
  char buf[256];
  std::snprintf(buf, sizeof buf, "%d,%d,%s,%g,%s,%lld,%.3f,%.3f,%.3f,%zu,%zu", r.probe_rows,
                r.build_rows, word(r.strings), r.selectivity, word(r.variant),
                static_cast<long long>(r.out_rows), r.step.median_ms, r.step.min_ms,
                r.hash_build_ms, r.step_peak_bytes, r.resident_bytes);
  return buf;
}

std::string summary(std::vector<Row> const& rows) {
  using Block = std::tuple<std::int32_t, std::int32_t, Strings>;
  std::map<Block, std::map<double, std::map<Variant, Row>>> blocks;
  for (Row const& r : rows) {
    blocks[{r.probe_rows, r.build_rows, r.strings}][r.selectivity].emplace(r.variant, r);
  }
  std::string out;
  char buf[256];
  for (auto const& [block, points] : blocks) {
    auto const& [probe, build, strings] = block;
    std::snprintf(buf, sizeof buf,
                  "\nprobe %d build %d strings %s\n"
                  "   sel   copy ms   mask ms  mask/copy  copy peak GiB  mask peak GiB\n",
                  probe, build, word(strings));
    out += buf;
    for (auto const& [s, variants] : points) {
      Row const& c = variants.at(Variant::Copy);
      Row const& m = variants.at(Variant::Mask);
      std::snprintf(buf, sizeof buf, "  %4.2f %9.1f %9.1f %9.2fx %14.2f %14.2f\n", s,
                    c.step.median_ms, m.step.median_ms, m.step.median_ms / c.step.median_ms,
                    gib(c.step_peak_bytes), gib(m.step_peak_bytes));
      out += buf;
    }
  }
  return out;
}

}  // namespace mask_bench
