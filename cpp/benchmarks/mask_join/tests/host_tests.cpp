// Host-only tests of the command line and the report: no device, no cuDF.
#include "options.hpp"
#include "report.hpp"

#include <cstdio>
#include <string>
#include <variant>
#include <vector>

using namespace mask_bench;

namespace {

int failures = 0;

void expect(bool ok, char const* what) {
  if (!ok) {
    std::fprintf(stderr, "FAIL: %s\n", what);
    ++failures;
  }
}

Options parsed(std::vector<std::string> const& args) {
  auto r = parse_options(args);
  if (auto* o = std::get_if<Options>(&r)) return *o;
  std::fprintf(stderr, "FAIL: expected options for a valid command line\n");
  ++failures;
  return {};
}

bool refused(std::vector<std::string> const& args, std::string const& fragment) {
  auto r = parse_options(args);
  auto* e = std::get_if<ParseError>(&r);
  return e && e->message.find(fragment) != std::string::npos;
}

void no_flags_give_the_default_grid() {
  Options o = parsed({});
  expect(o.probe_rows == 240'000'000, "default probe rows");
  expect(o.build_rows == std::vector<std::int32_t>{60'000'000, 6'000'000, 1'000'000, 100'000},
         "default build rows");
  expect(o.strings == std::vector<Strings>{Strings::Off, Strings::On}, "default strings");
  expect(o.selectivities == std::vector<double>{0.01, 0.05, 0.1, 0.2, 0.35, 0.5, 0.9, 0.99},
         "default selectivities");
  expect(o.warmup == 1 && o.reps == 5, "default reps");
  expect(o.pool_bytes == std::size_t{70} << 30, "default pool");
}

void flags_shrink_the_grid() {
  Options o = parsed({"--probe-rows", "1000", "--build-rows", "500,50", "--strings", "on",
                      "--selectivity", "0.5", "--warmup", "0", "--reps", "3", "--pool-gib", "4"});
  expect(o.probe_rows == 1000, "probe rows");
  expect(o.build_rows == std::vector<std::int32_t>{500, 50}, "build rows list");
  expect(o.strings == std::vector<Strings>{Strings::On}, "strings on");
  expect(o.selectivities == std::vector<double>{0.5}, "one selectivity");
  expect(o.warmup == 0 && o.reps == 3, "reps");
  expect(o.pool_bytes == std::size_t{4} << 30, "pool");
  expect(parsed({"--strings", "off"}).strings == std::vector<Strings>{Strings::Off}, "strings off");
  expect(parsed({"--strings", "both"}).strings == std::vector<Strings>{Strings::Off, Strings::On},
         "strings both");
}

void help_is_not_an_error() {
  expect(std::holds_alternative<Help>(parse_options({"--help"})), "--help");
  expect(std::holds_alternative<Help>(parse_options({"-h"})), "-h");
  expect(usage().find("--selectivity") != std::string::npos, "usage names the flags");
}

void bad_input_is_refused_by_name() {
  expect(refused({"--rows", "5"}, "unknown flag --rows"), "unknown flag");
  expect(refused({"--reps"}, "--reps needs a value"), "missing value");
  expect(refused({"--reps", "0"}, "--reps"), "zero reps");
  expect(refused({"--warmup", "-1"}, "--warmup"), "negative warmup");
  expect(refused({"--probe-rows", "12x"}, "--probe-rows"), "trailing junk");
  expect(refused({"--probe-rows", "0"}, "--probe-rows"), "zero probe rows");
  expect(refused({"--probe-rows", "2147483648"}, "--probe-rows"), "over cudf::size_type");
  expect(refused({"--build-rows", "10,,20"}, "--build-rows"), "empty list item");
  expect(refused({"--selectivity", "0"}, "--selectivity"), "zero selectivity");
  expect(refused({"--selectivity", "1.5"}, "--selectivity"), "selectivity over one");
  expect(refused({"--strings", "yes"}, "--strings"), "strings word");
  expect(refused({"--pool-gib", "0"}, "--pool-gib"), "empty pool");
  expect(refused({"--reps", "3", "--reps", "4"}, "--reps given twice"), "repeated flag");
}

void median_of_odd_and_even_counts() {
  Timing t = summarize({5.0, 1.0, 3.0});
  expect(t.median_ms == 3.0 && t.min_ms == 1.0, "odd count");
  t = summarize({4.0, 1.0, 3.0, 2.0});
  expect(t.median_ms == 2.5 && t.min_ms == 1.0, "even count");
}

Row row(Variant v, double s, double median) {
  return Row{240, 60, Strings::On, s, v, 120, Timing{median, median - 1}, 7.5, 2048, 4096};
}

void csv_line_matches_its_header() {
  expect(csv_header() ==
             "probe_rows,build_rows,strings,selectivity,variant,out_rows,median_ms,min_ms,"
             "hash_build_ms,step_peak_bytes,resident_bytes",
         "header");
  expect(csv_line(row(Variant::Mask, 0.05, 12.25)) ==
             "240,60,on,0.05,mask,120,12.250,11.250,7.500,2048,4096",
         "line");
}

void summary_puts_mask_over_copy_per_selectivity() {
  std::string s = summary({row(Variant::Copy, 0.5, 10.0), row(Variant::Mask, 0.5, 5.0)});
  expect(s.find("probe 240 build 60 strings on") != std::string::npos, "summary header");
  expect(s.find("0.50") != std::string::npos, "summary selectivity");
  expect(s.find("0.50x") != std::string::npos, "summary ratio mask/copy");
}

}  // namespace

int main() {
  no_flags_give_the_default_grid();
  flags_shrink_the_grid();
  help_is_not_an_error();
  bad_input_is_refused_by_name();
  median_of_odd_and_even_counts();
  csv_line_matches_its_header();
  summary_puts_mask_over_copy_per_selectivity();
  if (failures) {
    std::fprintf(stderr, "%d failed\n", failures);
    return 1;
  }
  std::fprintf(stderr, "host tests: all passed\n");
  return 0;
}
