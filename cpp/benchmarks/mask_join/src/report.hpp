// What a point's measurements become: the CSV on stdout and the summary on stderr.
#pragma once

#include "options.hpp"

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace mask_bench {

enum class Variant { Copy, Mask };

struct Timing {
  double median_ms;
  double min_ms;
};

// `ms` is non-empty.
Timing summarize(std::vector<double> ms);

struct Row {
  std::int32_t probe_rows;
  std::int32_t build_rows;
  Strings strings;
  double selectivity;
  Variant variant;
  std::int64_t out_rows;
  Timing step;
  double hash_build_ms;
  std::size_t step_peak_bytes;  // above what was allocated when the step began
  std::size_t resident_bytes;   // allocated when the step began: inputs and hash table
};

std::string csv_header();
std::string csv_line(Row const& row);
// One table per (probe rows, build rows, strings), a line per selectivity, copy beside mask.
std::string summary(std::vector<Row> const& rows);

}  // namespace mask_bench
