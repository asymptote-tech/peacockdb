// The benchmark's command line: the grid it sweeps and the pool it runs in. Host-only, so
// its tests build and run without a device.
#pragma once

#include <cstddef>
#include <cstdint>
#include <string>
#include <variant>
#include <vector>

namespace mask_bench {

enum class Strings { Off, On };

struct Options {
  std::int32_t probe_rows = 240'000'000;  // lineitem at sf40
  std::vector<std::int32_t> build_rows{60'000'000, 6'000'000, 1'000'000, 100'000};
  std::vector<Strings> strings{Strings::Off, Strings::On};
  std::vector<double> selectivities{0.01, 0.05, 0.1, 0.2, 0.35, 0.5, 0.9, 0.99};
  int warmup = 1;
  int reps = 5;
  // Explicit bytes, never a share of the card. The largest default point, copy at 0.99 with
  // strings, needs about 54 GiB (20 resident, 34 for the step); 70 fits an 80 GB H100.
  std::size_t pool_bytes = std::size_t{70} << 30;
};

struct Help {};
struct ParseError {
  std::string message;
};
using ParseResult = std::variant<Options, Help, ParseError>;

ParseResult parse_options(std::vector<std::string> const& args);
std::string usage();

}  // namespace mask_bench
