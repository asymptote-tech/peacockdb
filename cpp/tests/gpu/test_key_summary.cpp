/// `peacock_key_summary`: the range, the NULL count, the distinct count and at most the cap of
/// distinct values of one column of a resident table. Each column here is uploaded through
/// `peacock_handle_from_arrow`. The timed case reads a scatter's partition, since an uploaded
/// handle has no producer.
///
/// Part of `peacock_plan_tests`, whose `main()` (test_plan_executor.cpp) installs the pool.

#include "peacock_gpu.h"
#include "plan_executor.h"
#include "generated/gpu_plan_generated.h"

#include <arrow/api.h>
#include <arrow/c/bridge.h>

#include <flatbuffers/flatbuffers.h>
#include <gtest/gtest.h>

#include <algorithm>
#include <cstdint>
#include <cstdlib>
#include <limits>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

namespace {
namespace fb = peacock::plan;

constexpr uint64_t kCap = 50;

/// customer.parquet's c_custkey scanned alone.
flatbuffers::Offset<fb::PlanNode> custkey_scan(flatbuffers::FlatBufferBuilder& fbb) {
  const char* env = std::getenv("PEACOCK_TESTDATA_DIR");
  const std::string path =
      std::string(env ? env : PEACOCK_TESTDATA_DIR) + "/tpch.minimal/customer.parquet";
  auto field = fb::CreateField(fbb, fbb.CreateString("c_custkey"), fb::DataType_Int64, true);
  auto schema = fb::CreateSchema(fbb, fbb.CreateVector(std::vector{field}));
  auto paths = fbb.CreateVector(std::vector{fbb.CreateString(path)});
  auto scan = fb::CreateCudfScan(fbb, paths, schema, fbb.CreateVector(std::vector<uint32_t>{0}));
  return fb::CreatePlanNode(fbb, fb::PlanNodeKind_CudfScan, scan.Union());
}

std::vector<uint8_t> finish_plan(flatbuffers::FlatBufferBuilder& fbb,
                                 flatbuffers::Offset<fb::PlanNode> root) {
  fbb.Finish(fb::CreateGpuPlan(fbb, root));
  auto* ptr = fbb.GetBufferPointer();
  return {ptr, ptr + fbb.GetSize()};
}

/// The scan alone: the plan every case but the timed one loads.
std::vector<uint8_t> custkey_scan_plan() {
  flatbuffers::FlatBufferBuilder fbb;
  return finish_plan(fbb, custkey_scan(fbb));
}

/// The scan scattered by c_custkey over `lanes` partitions, at seq 1.
std::vector<uint8_t> custkey_scatter_plan(uint32_t lanes) {
  flatbuffers::FlatBufferBuilder fbb;
  auto scan = custkey_scan(fbb);
  auto name = fbb.CreateString("c_custkey");
  auto key = fb::CreateExpr(fbb, fb::ExprNode_ColumnRef, fb::CreateColumnRef(fbb, 0, name).Union());
  auto keys = fbb.CreateVector(std::vector<flatbuffers::Offset<fb::Expr>>{key});
  auto rp = fb::CreateCudfRepartition(fbb, fb::PartitioningKind_Hash, lanes, keys, scan);
  return finish_plan(fbb, fb::CreatePlanNode(fbb, fb::PlanNodeKind_CudfRepartition, rp.Union()));
}

/// The C ABI over the loaded plan, released in the order the header requires.
class CApiPlan {
 public:
  explicit CApiPlan(const std::vector<uint8_t>& plan = custkey_scan_plan()) {
    EXPECT_EQ(peacock_executor_create(/*gpu_memory_limit=*/0, &ex_), 0);
    uint64_t nodes = 0;
    EXPECT_EQ(peacock_executor_begin_plan(ex_, plan.data(), plan.size(), &nodes), 0);
  }
  ~CApiPlan() {
    peacock_executor_end_plan(ex_);
    peacock_executor_destroy(ex_);
  }
  peacock_executor_t* get() { return ex_; }
  std::string last_error() { return peacock_last_error(ex_); }

 private:
  peacock_executor_t* ex_ = nullptr;
};

/// A timing loan, so a failing expectation cannot leave the process-global switch on.
struct TimingOn {
  TimingOn() { peacock::set_node_timing(peacock::NodeTiming::Events); }
  ~TimingOn() { peacock::set_node_timing(peacock::NodeTiming::Off); }
};

/// `values` as a column of `type`, each `nullopt` a NULL.
template <class ArrowType, class Value>
std::shared_ptr<arrow::Array> column(std::shared_ptr<arrow::DataType> type,
                                     const std::vector<std::optional<Value>>& values) {
  arrow::NumericBuilder<ArrowType> builder(type, arrow::default_memory_pool());
  for (const auto& value : values) {
    if (value)
      EXPECT_TRUE(builder.Append(static_cast<typename ArrowType::c_type>(*value)).ok());
    else
      EXPECT_TRUE(builder.AppendNull().ok());
  }
  return builder.Finish().ValueOrDie();
}

/// `columns` uploaded as one table.
uint64_t upload(CApiPlan& plan, const std::vector<std::shared_ptr<arrow::Array>>& columns) {
  arrow::FieldVector fields;
  for (size_t i = 0; i < columns.size(); ++i)
    fields.push_back(arrow::field("c" + std::to_string(i), columns[i]->type()));
  const int64_t rows = columns.empty() ? 0 : columns[0]->length();
  auto batch = arrow::RecordBatch::Make(arrow::schema(fields), rows, columns);
  auto strukt = batch->ToStructArray().ValueOrDie();
  ArrowArray c_array;
  ArrowSchema c_schema;
  EXPECT_TRUE(arrow::ExportArray(*strukt, &c_array, &c_schema).ok());
  uint64_t handle = 0;
  EXPECT_EQ(peacock_handle_from_arrow(plan.get(), &c_schema, &c_array, &handle), 0)
      << plan.last_error();
  c_array.release(&c_array);
  c_schema.release(&c_schema);
  return handle;
}

/// What the call answers, and the values it wrote, each `value_bytes / 8` words.
struct Answer {
  int rc = 0;
  PeacockKeySummary summary{};
  std::vector<uint64_t> words;
};

Answer key_summary(CApiPlan& plan, uint64_t handle, uint64_t column = 0) {
  Answer answer;
  answer.words.assign(2 * kCap, 0);
  answer.rc =
      peacock_key_summary(plan.get(), handle, column, kCap, answer.words.data(), &answer.summary);
  answer.words.resize(answer.summary.values_written * (answer.summary.value_bytes / 8));
  return answer;
}

/// The 8-byte values written, as signed integers, ascending.
std::vector<int64_t> signed_values(const Answer& answer) {
  std::vector<int64_t> out(answer.words.begin(), answer.words.end());
  std::sort(out.begin(), out.end());
  return out;
}

const std::vector<std::optional<int64_t>> kSigned{5, -3, 5, std::nullopt, 7, -100};

TEST(KeySummary, SignedIntegersAndTimestampsReadTheirRangeTheirValuesAndTheirNull) {
  CApiPlan plan;
  const std::vector<std::pair<std::string, std::shared_ptr<arrow::Array>>> columns{
      {"int8", column<arrow::Int8Type>(arrow::int8(), kSigned)},
      {"int16", column<arrow::Int16Type>(arrow::int16(), kSigned)},
      {"int32", column<arrow::Int32Type>(arrow::int32(), kSigned)},
      {"int64", column<arrow::Int64Type>(arrow::int64(), kSigned)},
      {"date32", column<arrow::Date32Type>(arrow::date32(), kSigned)},
      {"timestamp[s]",
       column<arrow::TimestampType>(arrow::timestamp(arrow::TimeUnit::SECOND), kSigned)},
      {"timestamp[ms]",
       column<arrow::TimestampType>(arrow::timestamp(arrow::TimeUnit::MILLI), kSigned)},
      {"timestamp[us, +02:00]",
       column<arrow::TimestampType>(arrow::timestamp(arrow::TimeUnit::MICRO, "+02:00"), kSigned)},
      {"timestamp[ns]",
       column<arrow::TimestampType>(arrow::timestamp(arrow::TimeUnit::NANO), kSigned)},
  };
  for (const auto& [name, array] : columns) {
    auto answer = key_summary(plan, upload(plan, {array}));
    ASSERT_EQ(answer.rc, 0) << name << ": " << plan.last_error();
    EXPECT_EQ(answer.summary.rows, 6u) << name;
    EXPECT_EQ(answer.summary.null_count, 1u) << name;
    EXPECT_EQ(answer.summary.distinct_count, 4u) << name;
    EXPECT_EQ(answer.summary.has_range, 1u) << name;
    EXPECT_EQ(answer.summary.value_bytes, 8u) << name;
    EXPECT_EQ(static_cast<int64_t>(answer.summary.min[0]), -100) << name;
    EXPECT_EQ(static_cast<int64_t>(answer.summary.max[0]), 7) << name;
    EXPECT_EQ(signed_values(answer), (std::vector<int64_t>{-100, -3, 5, 7})) << name;
  }
}

TEST(KeySummary, UnsignedIntegersAreZeroExtended) {
  CApiPlan plan;
  const std::vector<std::optional<uint64_t>> small{5, 3, 5, std::nullopt, 200};
  const std::vector<std::pair<std::string, std::shared_ptr<arrow::Array>>> columns{
      {"uint8", column<arrow::UInt8Type>(arrow::uint8(), small)},
      {"uint16", column<arrow::UInt16Type>(arrow::uint16(), small)},
      {"uint32", column<arrow::UInt32Type>(arrow::uint32(), small)},
      {"uint64", column<arrow::UInt64Type>(arrow::uint64(), small)},
  };
  for (const auto& [name, array] : columns) {
    auto answer = key_summary(plan, upload(plan, {array}));
    ASSERT_EQ(answer.rc, 0) << name << ": " << plan.last_error();
    EXPECT_EQ(answer.summary.min[0], 3u) << name;
    EXPECT_EQ(answer.summary.max[0], 200u) << name;
    auto words = answer.words;
    std::sort(words.begin(), words.end());
    EXPECT_EQ(words, (std::vector<uint64_t>{3, 5, 200})) << name;
  }
  const uint64_t top = std::numeric_limits<uint64_t>::max();
  auto answer = key_summary(
      plan, upload(plan, {column<arrow::UInt64Type>(
                             arrow::uint64(), std::vector<std::optional<uint64_t>>{top, 1})}));
  ASSERT_EQ(answer.rc, 0) << plan.last_error();
  EXPECT_EQ(answer.summary.min[0], 1u);
  EXPECT_EQ(answer.summary.max[0], top) << "the bits of a UINT64 above INT64_MAX";
}

TEST(KeySummary, AWideDecimalIsSixteenBytesLowWordFirst) {
  CApiPlan plan;
  arrow::Decimal128Builder builder(arrow::decimal128(38, 4), arrow::default_memory_pool());
  const arrow::Decimal128 wide(/*high=*/3, /*low=*/7);
  const arrow::Decimal128 negative(-12345);
  ASSERT_TRUE(builder.Append(wide).ok());
  ASSERT_TRUE(builder.AppendNull().ok());
  ASSERT_TRUE(builder.Append(negative).ok());
  ASSERT_TRUE(builder.Append(wide).ok());
  auto answer = key_summary(plan, upload(plan, {builder.Finish().ValueOrDie()}));
  ASSERT_EQ(answer.rc, 0) << plan.last_error();
  EXPECT_EQ(answer.summary.value_bytes, 16u);
  EXPECT_EQ(answer.summary.null_count, 1u);
  EXPECT_EQ(answer.summary.distinct_count, 2u);
  EXPECT_EQ(answer.summary.min[0], negative.low_bits());
  EXPECT_EQ(answer.summary.min[1], static_cast<uint64_t>(negative.high_bits()));
  EXPECT_EQ(answer.summary.max[0], 7u);
  EXPECT_EQ(answer.summary.max[1], 3u);
  ASSERT_EQ(answer.words.size(), 4u);
}

TEST(KeySummary, AnEmptyColumnAndAnAllNullColumnHaveNoRangeAndNoValue) {
  CApiPlan plan;
  using Values = std::vector<std::optional<int64_t>>;
  for (const auto& values : {Values{}, Values{std::nullopt, std::nullopt}}) {
    auto answer =
        key_summary(plan, upload(plan, {column<arrow::Int64Type>(arrow::int64(), values)}));
    ASSERT_EQ(answer.rc, 0) << plan.last_error();
    EXPECT_EQ(answer.summary.rows, values.size());
    EXPECT_EQ(answer.summary.null_count, values.size());
    EXPECT_EQ(answer.summary.distinct_count, 0u);
    EXPECT_EQ(answer.summary.has_range, 0u);
    EXPECT_EQ(answer.summary.values_written, 0u);
  }
}

TEST(KeySummary, FiftyValuesAreWrittenAndFiftyOneKeepTheRangeAlone) {
  CApiPlan plan;
  std::vector<std::optional<int64_t>> fifty;
  for (int64_t v = 0; v < 50; ++v) fifty.push_back(v * 7 - 100);
  auto with_null = fifty;
  with_null.insert(with_null.begin() + 25, std::nullopt);
  auto fifty_one = fifty;
  fifty_one.push_back(250);

  auto listed = key_summary(plan, upload(plan, {column<arrow::Int64Type>(arrow::int64(), fifty)}));
  ASSERT_EQ(listed.rc, 0) << plan.last_error();
  EXPECT_EQ(listed.summary.values_written, 50u);
  EXPECT_EQ(signed_values(listed).front(), -100);
  EXPECT_EQ(signed_values(listed).back(), 243);

  auto nulled =
      key_summary(plan, upload(plan, {column<arrow::Int64Type>(arrow::int64(), with_null)}));
  ASSERT_EQ(nulled.rc, 0) << plan.last_error();
  EXPECT_EQ(nulled.summary.null_count, 1u);
  EXPECT_EQ(signed_values(nulled), signed_values(listed));

  auto ranged =
      key_summary(plan, upload(plan, {column<arrow::Int64Type>(arrow::int64(), fifty_one)}));
  ASSERT_EQ(ranged.rc, 0) << plan.last_error();
  EXPECT_EQ(ranged.summary.distinct_count, 51u);
  EXPECT_EQ(ranged.summary.values_written, 0u);
  EXPECT_EQ(static_cast<int64_t>(ranged.summary.min[0]), -100);
  EXPECT_EQ(static_cast<int64_t>(ranged.summary.max[0]), 250);
}

TEST(KeySummary, ARefusedCallLeavesTheSessionAndTheHandleStanding) {
  CApiPlan plan;
  arrow::DoubleBuilder floats;
  ASSERT_TRUE(floats.Append(1.5).ok());
  const uint64_t handle = upload(
      plan, {column<arrow::Int64Type>(arrow::int64(), std::vector<std::optional<int64_t>>{4}),
             floats.Finish().ValueOrDie()});

  EXPECT_NE(key_summary(plan, handle, 1).rc, 0);
  EXPECT_NE(plan.last_error().find("a double column"), std::string::npos) << plan.last_error();
  EXPECT_NE(key_summary(plan, handle, 2).rc, 0);
  EXPECT_NE(plan.last_error().find("column 2"), std::string::npos) << plan.last_error();

  auto answer = key_summary(plan, handle, 0);
  ASSERT_EQ(answer.rc, 0) << plan.last_error();
  EXPECT_EQ(signed_values(answer), (std::vector<int64_t>{4}));
  uint8_t* ipc = nullptr;
  uint64_t len = 0;
  EXPECT_EQ(peacock_result_from_handle(plan.get(), handle, 0, UINT64_MAX, nullptr, 0, &ipc, &len),
            0)
      << plan.last_error();
  EXPECT_GT(len, 0u);
  peacock_result_free(ipc);
}

TEST(KeySummary, IsARegionOfTheNodeThatProducedTheHandle) {
  TimingOn timing;
  // A scatter, so the handle read comes from seq 1 and not from the seq-0 default.
  CApiPlan plan(custkey_scatter_plan(4));
  std::vector<uint32_t> groups{1};
  uint64_t scanned = 0;
  ASSERT_EQ(peacock_executor_execute_scan_rowgroups(plan.get(), 0, groups.data(), groups.size(),
                                                    &scanned, nullptr),
            0)
      << plan.last_error();
  uint64_t counts[1] = {1};
  uint64_t parts[4] = {};
  PeacockNodeStats stats[4] = {};
  uint64_t produced = 0;
  ASSERT_EQ(
      peacock_executor_execute_node(plan.get(), 1, &scanned, counts, 1, parts, 4, &produced, stats),
      0)
      << plan.last_error();
  ASSERT_EQ(produced, 4u);
  auto answer = key_summary(plan, parts[2]);
  ASSERT_EQ(answer.rc, 0) << plan.last_error();
  EXPECT_EQ(answer.summary.has_range, 1u);

  // The scan, the scatter's four partitions, and the summary.
  uint64_t count = 0;
  std::vector<PeacockNodeRegion> regions(8);
  ASSERT_EQ(
      peacock_executor_collect_node_regions(plan.get(), regions.data(), regions.size(), &count), 0)
      << plan.last_error();
  ASSERT_EQ(count, 6u);
  EXPECT_EQ(regions[5].seq, 1u);
  EXPECT_EQ(regions[5].call_index, 1u);
}

}  // namespace
