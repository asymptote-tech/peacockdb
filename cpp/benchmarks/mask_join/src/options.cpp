#include "options.hpp"

#include <charconv>
#include <cstdlib>
#include <limits>
#include <set>
#include <sstream>

namespace mask_bench {
namespace {

struct Refusal {
  std::string message;
};

template <typename T>
T number(std::string const& flag, std::string const& text, T lo, T hi) {
  T v{};
  auto [end, ec] = std::from_chars(text.data(), text.data() + text.size(), v);
  if (ec != std::errc{} || end != text.data() + text.size() || v < lo || v > hi) {
    std::ostringstream m;
    m << flag << " wants a number in [" << lo << ", " << hi << "], got '" << text << "'";
    throw Refusal{m.str()};
  }
  return v;
}

double fraction(std::string const& flag, std::string const& text) {
  char* end = nullptr;
  double v = std::strtod(text.c_str(), &end);
  if (text.empty() || *end != '\0' || !(v > 0.0 && v <= 1.0)) {
    throw Refusal{flag + " wants a fraction in (0, 1], got '" + text + "'"};
  }
  return v;
}

template <typename F>
auto list(std::string const& flag, std::string const& text, F item) {
  std::vector<decltype(item(flag, text))> out;
  std::size_t start = 0;
  while (true) {
    std::size_t comma = text.find(',', start);
    std::string part = text.substr(start, comma - start);
    if (part.empty()) throw Refusal{flag + " has an empty item in '" + text + "'"};
    out.push_back(item(flag, part));
    if (comma == std::string::npos) return out;
    start = comma + 1;
  }
}

std::int32_t rows(std::string const& flag, std::string const& text) {
  return number<std::int32_t>(flag, text, 1, std::numeric_limits<std::int32_t>::max());
}

std::vector<Strings> strings_word(std::string const& text) {
  if (text == "off") return {Strings::Off};
  if (text == "on") return {Strings::On};
  if (text == "both") return {Strings::Off, Strings::On};
  throw Refusal{"--strings wants off, on or both, got '" + text + "'"};
}

}  // namespace

ParseResult parse_options(std::vector<std::string> const& args) {
  Options o;
  std::set<std::string> seen;
  try {
    for (std::size_t i = 0; i < args.size(); ++i) {
      std::string const& flag = args[i];
      if (flag == "-h" || flag == "--help") return Help{};
      if (!seen.insert(flag).second) throw Refusal{flag + " given twice"};
      auto value = [&]() -> std::string const& {
        if (i + 1 >= args.size()) throw Refusal{flag + " needs a value"};
        return args[++i];
      };
      if (flag == "--probe-rows") {
        o.probe_rows = rows(flag, value());
      } else if (flag == "--build-rows") {
        o.build_rows = list(flag, value(), rows);
      } else if (flag == "--strings") {
        o.strings = strings_word(value());
      } else if (flag == "--selectivity") {
        o.selectivities = list(flag, value(), fraction);
      } else if (flag == "--warmup") {
        o.warmup = number<int>(flag, value(), 0, 100);
      } else if (flag == "--reps") {
        o.reps = number<int>(flag, value(), 1, 100);
      } else if (flag == "--pool-gib") {
        o.pool_bytes = std::size_t{number<unsigned>(flag, value(), 1, 1024)} << 30;
      } else {
        throw Refusal{"unknown flag " + flag + " (--help lists them)"};
      }
    }
  } catch (Refusal const& r) {
    return ParseError{r.message};
  }
  return o;
}

std::string usage() {
  return "mask_bench: hash join after a filtering copy versus after a null mask on the probe key\n"
         "\n"
         "  --probe-rows N         probe table rows (240000000)\n"
         "  --build-rows N[,N...]  build table rows, one block each "
         "(60000000,6000000,1000000,100000)\n"
         "  --strings off|on|both  the probe's string payload column (both)\n"
         "  --selectivity S[,S...] fraction of probe rows kept, in (0, 1] "
         "(0.01,0.05,0.1,0.2,0.35,0.5,0.9,0.99)\n"
         "  --warmup N             untimed runs per variant and point (1)\n"
         "  --reps N               timed runs per variant and point (5)\n"
         "  --pool-gib G           the rmm pool, reserved whole at start (70)\n"
         "\n"
         "CSV on stdout, progress and the summary on stderr.\n";
}

}  // namespace mask_bench
