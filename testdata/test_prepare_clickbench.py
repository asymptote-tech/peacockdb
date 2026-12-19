#!/usr/bin/env python3
"""ClickBench's preparation, its 43 query texts and its S3 expectations.

Preparation runs `clickbench/prepare.sql` through the DuckDB CLI over small source files that
pyarrow writes in the source's own types. The refusals run `prepare_clickbench.sh` from a copy
of itself whose `source.sha256` pins the small files. Needs the build image: its DuckDB CLI and
pyarrow.

Run: scripts/build-test.sh -- python3 testdata/test_prepare_clickbench.py
"""

import datetime
import hashlib
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest

import pyarrow as pa
import pyarrow.parquet as pq

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parent
sys.path.insert(0, str(REPO / "scripts"))

import dataset_checks as dc  # noqa: E402

DUCKDB = os.environ.get("DUCKDB") or shutil.which("duckdb")
PREPARE_SQL = HERE / "clickbench" / "prepare.sql"
QUERIES = HERE / "clickbench-queries"
UPSTREAM = HERE / "clickbench" / "queries-upstream.sql"
SOURCE_PINS = HERE / "clickbench" / "source.sha256"

S = pa.string()
B = pa.binary()
I16 = pa.int16()
I32 = pa.int32()
I64 = pa.int64()

# The source's arrow types, as pyarrow reads `hits_<n>.parquet`.
SOURCE_TYPES = {
    "WatchID": I64, "JavaEnable": I16, "Title": B, "GoodEvent": I16, "EventTime": I64,
    "EventDate": pa.uint16(), "CounterID": I32, "ClientIP": I32, "RegionID": I32, "UserID": I64,
    "CounterClass": I16, "OS": I16, "UserAgent": I16, "URL": B, "Referer": B, "IsRefresh": I16,
    "RefererCategoryID": I16, "RefererRegionID": I32, "URLCategoryID": I16, "URLRegionID": I32,
    "ResolutionWidth": I16, "ResolutionHeight": I16, "ResolutionDepth": I16, "FlashMajor": I16,
    "FlashMinor": I16, "FlashMinor2": B, "NetMajor": I16, "NetMinor": I16, "UserAgentMajor": I16,
    "UserAgentMinor": B, "CookieEnable": I16, "JavascriptEnable": I16, "IsMobile": I16,
    "MobilePhone": I16, "MobilePhoneModel": B, "Params": B, "IPNetworkID": I32,
    "TraficSourceID": I16, "SearchEngineID": I16, "SearchPhrase": B, "AdvEngineID": I16,
    "IsArtifical": I16, "WindowClientWidth": I16, "WindowClientHeight": I16, "ClientTimeZone": I16,
    "ClientEventTime": I64, "SilverlightVersion1": I16, "SilverlightVersion2": I16,
    "SilverlightVersion3": I32, "SilverlightVersion4": I16, "PageCharset": B, "CodeVersion": I32,
    "IsLink": I16, "IsDownload": I16, "IsNotBounce": I16, "FUniqID": I64, "OriginalURL": B,
    "HID": I32, "IsOldCounter": I16, "IsEvent": I16, "IsParameter": I16, "DontCountHits": I16,
    "WithHash": I16, "HitColor": B, "LocalEventTime": I64, "Age": I16, "Sex": I16, "Income": I16,
    "Interests": I16, "Robotness": I16, "RemoteIP": I32, "WindowName": I32, "OpenerName": I32,
    "HistoryLength": I16, "BrowserLanguage": B, "BrowserCountry": B, "SocialNetwork": B,
    "SocialAction": B, "HTTPError": I16, "SendTiming": I32, "DNSTiming": I32, "ConnectTiming": I32,
    "ResponseStartTiming": I32, "ResponseEndTiming": I32, "FetchTiming": I32,
    "SocialSourceNetworkID": I16, "SocialSourcePage": B, "ParamPrice": I64, "ParamOrderID": B,
    "ParamCurrency": B, "ParamCurrencyID": I16, "OpenstatServiceName": B, "OpenstatCampaignID": B,
    "OpenstatAdID": B, "OpenstatSourceID": B, "UTMSource": B, "UTMMedium": B, "UTMCampaign": B,
    "UTMContent": B, "UTMTerm": B, "FromTag": B, "HasGCLID": I16, "RefererHash": I64,
    "URLHash": I64, "CLID": I32,
}

DAY = 15901  # 2013-07-15
SECOND = 1373860800  # 2013-07-15 04:00:00


def source_table(watch_ids, title=b"Google search"):
    """Rows in the source's types; `WatchID` numbers them, so the order is readable back."""
    n = len(watch_ids)
    cols = {}
    for name, t in SOURCE_TYPES.items():
        if t == B:
            values = [title if name == "Title" else b"http://www.google.com/x" for _ in range(n)]
        elif name == "EventDate":
            values = [DAY] * n
        elif name == "EventTime":
            values = [SECOND + i for i in range(n)]
        elif name == "WatchID":
            values = list(watch_ids)
        elif name == "CounterID":
            values = [62] * n
        else:
            values = [i % 3 for i in range(n)]
        cols[name] = pa.array(values, type=t)
    return pa.table(cols)


def write_source(path, table):
    pq.write_table(table, path)


def run_duckdb(sql, cwd):
    return subprocess.run([DUCKDB, "-c", sql], cwd=cwd, capture_output=True, text=True, timeout=120)


def prepare(sources, out):
    files = "[" + ", ".join(f"'{p}'" for p in sources) + "]"
    sql = PREPARE_SQL.read_text().replace("@FILES@", files).replace("@OUT@", str(out))
    return run_duckdb("SET threads=1; " + sql, out.parent)


def sha256(path):
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()


class Preparation(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp())
        self.first = self.tmp / "hits_0.parquet"
        self.second = self.tmp / "hits_1.parquet"
        write_source(self.first, source_table(range(0, 5)))
        write_source(self.second, source_table(range(5, 8)))

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def prepared(self, name="hits.parquet"):
        out = self.tmp / name
        r = prepare([self.first, self.second], out)
        self.assertEqual(r.returncode, 0, r.stderr)
        return out

    def test_preparation_changes_the_three_kinds_of_column_and_no_other(self):
        names, _ = dc.expected_columns("clickbench", "hits")
        self.assertEqual(list(SOURCE_TYPES), names)
        self.assertEqual(len(names), 105)
        out = self.prepared()
        self.assertEqual(sorted(p.name for p in self.tmp.iterdir() if p.suffix == ".parquet"),
                         ["hits.parquet", "hits_0.parquet", "hits_1.parquet"])
        schema = pq.read_schema(out)
        self.assertEqual(schema.names, list(SOURCE_TYPES))
        for name, t in SOURCE_TYPES.items():
            want = {"EventDate": pa.date32(), "EventTime": pa.timestamp("us")}.get(name, S if t == B else t)
            self.assertEqual(schema.field(name).type, want, name)

    def test_a_day_number_is_a_date_and_a_second_count_a_timestamp(self):
        t = pq.read_table(self.prepared(), columns=["EventDate", "EventTime"])
        self.assertEqual(t["EventDate"][0].as_py(), datetime.date(2013, 7, 15))
        self.assertEqual(t["EventTime"][0].as_py(), datetime.datetime(2013, 7, 15, 4, 0, 0))

    def test_the_rows_of_the_second_file_follow_the_first(self):
        t = pq.read_table(self.prepared(), columns=["WatchID"])
        self.assertEqual(t["WatchID"].to_pylist(), list(range(8)))

    def test_two_preparations_give_the_same_bytes(self):
        self.assertEqual(sha256(self.prepared("a.parquet")), sha256(self.prepared("b.parquet")))


class Tree:
    """A copy of the script and what it reads, with ten small sources and their pins."""

    def __init__(self, tmp, bad_utf8=False):
        self.root = pathlib.Path(tmp) / "repo"
        for rel in ("testdata/prepare_clickbench.sh", "testdata/clickbench/prepare.sql",
                    "scripts/dataset_checks.py", "scripts/lib/pinned.sh"):
            (self.root / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(REPO / rel, self.root / rel)
        self.testdata = self.root / "testdata"
        self.sources = pathlib.Path(tmp) / "sources"
        self.sources.mkdir()
        pins = []
        for n in range(10):
            title = b"\xff\xfe not utf-8" if bad_utf8 and n == 3 else b"Google search"
            write_source(self.sources / f"hits_{n}.parquet", source_table(range(n * 2, n * 2 + 2), title))
            pins.append(f"{sha256(self.sources / f'hits_{n}.parquet')}  hits_{n}.parquet\n")
        (self.testdata / "clickbench/source.sha256").write_text("".join(pins))
        self.bin = pathlib.Path(tmp) / "bin"
        self.bin.mkdir()
        self.curl_log = pathlib.Path(tmp) / "curl.log"
        self.install("curl", f"#!/bin/sh\necho \"$@\" >> {self.curl_log}\nexit 22\n")
        self.env = {k: v for k, v in os.environ.items() if k not in ("CI", "GITHUB_ACTIONS", "PEACOCK_NO_FETCH")}
        self.env["PATH"] = f"{self.bin}:{self.env['PATH']}"

    def install(self, name, text):
        (self.bin / name).write_text(text)
        (self.bin / name).chmod(0o755)

    def run(self, *args, env=None):
        return subprocess.run(["bash", str(self.testdata / "prepare_clickbench.sh"), *args],
                              capture_output=True, text=True, timeout=120, env={**self.env, **(env or {})})


class Refusals(unittest.TestCase):
    def test_a_string_that_is_not_utf8_stops_preparation_and_leaves_no_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            tree = Tree(tmp, bad_utf8=True)
            r = tree.run("--sf", "1", "--source-dir", str(tree.sources))
            self.assertNotEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertIn("Invalid string encoding", r.stderr)
            the_set = tree.testdata / "clickbench.sf1"
            self.assertEqual(list(the_set.iterdir()) if the_set.exists() else [], [])
            self.assertEqual([p.name for p in tree.testdata.iterdir() if p.name.endswith(".part")], [])

    def test_a_duckdb_other_than_1_5_4_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            tree = Tree(tmp)
            tree.install("duckdb", "#!/bin/sh\necho 'v1.4.0 b8a06e4a22'\n")
            r = tree.run("--sf", "1", "--source-dir", str(tree.sources), env={"DUCKDB": str(tree.bin / "duckdb")})
            self.assertNotEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertIn("v1.5.4", r.stderr)
            self.assertIn("v1.4.0", r.stderr)
            self.assertFalse((tree.testdata / "clickbench.sf1").exists())

    def test_a_download_under_ci_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            tree = Tree(tmp)
            (tree.sources / "hits_7.parquet").unlink()
            for var in ("CI", "GITHUB_ACTIONS", "PEACOCK_NO_FETCH"):
                r = tree.run("--sf", "1", "--source-dir", str(tree.sources), env={var: "1"})
                self.assertNotEqual(r.returncode, 0, (var, r.stdout, r.stderr))
                self.assertIn("hits_7.parquet", r.stderr, var)
            self.assertFalse(tree.curl_log.exists(), tree.curl_log.read_text() if tree.curl_log.exists() else "")


# The four changes of the spec's "The queries", then the tie-break keys, each applied once.
CHANGES = [
    ('to_timestamp_seconds("EventTime")', '"EventTime"'),
    ("octet_length(", "length("),
]
TIE_BREAK_KEYS = {
    19: ("ORDER BY COUNT(*) DESC", ', "UserID", m, "SearchPhrase"'),
    22: ("ORDER BY c DESC", ', "SearchPhrase"'),
    23: ("ORDER BY c DESC", ', "SearchPhrase"'),
    25: ('ORDER BY "EventTime"', ', "WatchID"'),
    31: ("ORDER BY c DESC", ', "SearchEngineID", "ClientIP"'),
    32: ("ORDER BY c DESC", ', "WatchID", "ClientIP"'),
    33: ("ORDER BY c DESC", ', "WatchID", "ClientIP"'),
    39: ("ORDER BY PageViews DESC", ', "URL"'),
    40: ("ORDER BY PageViews DESC", ', "TraficSourceID", "SearchEngineID", "AdvEngineID", Src, Dst'),
    41: ("ORDER BY PageViews DESC", ', "URLHash", "EventDate"'),
    42: ("ORDER BY PageViews DESC", ', "WindowClientWidth", "WindowClientHeight"'),
}
CHANGED = {19, 28, 29, 43}


def shared_texts():
    upstream = UPSTREAM.read_text().splitlines()
    out = []
    for i, q in enumerate(upstream, 1):
        for old, new in CHANGES:
            q = q.replace(old, new)
        if i in TIE_BREAK_KEYS:
            order, keys = TIE_BREAK_KEYS[i]
            assert q.count(order) == 1, (i, order)
            q = q.replace(order, order + keys)
        out.append(q)
    return out


class Texts(unittest.TestCase):
    def test_the_texts_are_the_pinned_source_with_the_listed_changes(self):
        pins = SOURCE_PINS.read_text().splitlines()
        self.assertEqual(len(pins), 101)
        self.assertEqual(pins[-1], f"{sha256(UPSTREAM)}  queries-upstream.sql")
        upstream = UPSTREAM.read_text().splitlines()
        self.assertEqual(len(upstream), 43)
        self.assertEqual({i for i, q in enumerate(upstream, 1) if any(old in q for old, _ in CHANGES)}, CHANGED)
        texts = shared_texts()
        self.assertEqual(sorted(p.name for p in QUERIES.iterdir()), sorted(f"q{i}.sql" for i in range(1, 44)))
        for i, q in enumerate(texts, 1):
            self.assertEqual((QUERIES / f"q{i}.sql").read_text(), q + "\n", f"q{i}")

    def test_every_text_runs_on_duckdb(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = pathlib.Path(tmp)
            write_source(tmp / "hits_0.parquet", source_table(range(0, 50)))
            r = prepare([tmp / "hits_0.parquet"], tmp / "hits.parquet")
            self.assertEqual(r.returncode, 0, r.stderr)
            view = f"CREATE VIEW hits AS SELECT * FROM read_parquet('{tmp / 'hits.parquet'}');"
            for i in range(1, 44):
                r = run_duckdb(view + (QUERIES / f"q{i}.sql").read_text(), tmp)
                self.assertEqual(r.returncode, 0, f"q{i}: {r.stderr}")


class S3Expectations(unittest.TestCase):
    def test_the_clickbench_bucket_holds_hits(self):
        self.assertEqual(dc.tables_for("clickbench"), ["hits"])
        self.assertEqual(dc.expected_rows("clickbench", "hits", 1), (10_000_000, 0.0))
        self.assertEqual(dc.expected_rows("clickbench", "hits", 10), (99_997_497, 0.0))

    def test_the_expected_types_are_what_preparation_writes(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = pathlib.Path(tmp)
            write_source(tmp / "hits_0.parquet", source_table(range(3)))
            r = prepare([tmp / "hits_0.parquet"], tmp / "hits.parquet")
            self.assertEqual(r.returncode, 0, r.stderr)
            schema = pq.read_schema(tmp / "hits.parquet")
            want = dc.expected_types("clickbench", "hits")
            self.assertEqual(sorted(want), ["EventDate", "EventTime", "URL"])
            for name, t in want.items():
                self.assertEqual(str(schema.field(name).type), t, name)


if __name__ == "__main__":
    unittest.main()
