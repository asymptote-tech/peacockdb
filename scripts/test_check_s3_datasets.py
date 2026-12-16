#!/usr/bin/env python3
"""`check_s3_datasets.py`'s reading of a committed sf40 sidecar: each table's fingerprint made
again from its footer through `stats.py`, a footer it could not read, and a sidecar whose
bucket is not yet published. Local parquet, no bucket and no credentials.

Run: python3 scripts/test_check_s3_datasets.py
"""

import os
import pathlib
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import pyarrow as pa  # noqa: E402
import pyarrow.parquet as pq  # noqa: E402

import check_s3_datasets as cs  # noqa: E402


def footer(scratch: str, values: list) -> object:
    path = pathlib.Path(scratch) / "t.parquet"
    pq.write_table(pa.table({"k": pa.array(values, pa.int64())}), path)
    return pq.ParquetFile(path).metadata


class Fingerprints(unittest.TestCase):
    def test_a_footer_that_matches_its_sidecar_fails_nothing(self):
        with tempfile.TemporaryDirectory() as scratch:
            metadata = footer(scratch, [1, 2, 3])
            document = {"tables": {"t": {"fingerprint": cs.fingerprint(metadata)}}}
            self.assertEqual(cs.fingerprint_failures(document, {"t": metadata}), [])

    def test_a_footer_whose_statistics_moved_is_named(self):
        with tempfile.TemporaryDirectory() as scratch:
            document = {"tables": {"t": {"fingerprint": cs.fingerprint(footer(scratch, [1, 2, 3]))}}}
            moved = footer(scratch, [1, 2, 4])
            failures = cs.fingerprint_failures(document, {"t": moved})
        self.assertEqual(len(failures), 1)
        self.assertIn("t's fingerprint", failures[0])

    def test_a_table_whose_footer_was_not_read_is_named(self):
        with tempfile.TemporaryDirectory() as scratch:
            document = {"tables": {"t": {"fingerprint": cs.fingerprint(footer(scratch, [1]))}}}
        failures = cs.fingerprint_failures(document, {})
        self.assertEqual(len(failures), 1)
        self.assertIn("t ", failures[0])


class Unpublished(unittest.TestCase):
    def test_a_bucket_without_a_manifest_passes_unless_its_sidecar_is_committed(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = pathlib.Path(scratch)
            (root / "testdata" / "stats").mkdir(parents=True)
            self.assertEqual(cs.unpublished("tpch", 40, root), 0)
            (root / "testdata" / "stats" / "tpch.sf40.hll.json").write_text("{}")
            self.assertEqual(cs.unpublished("tpch", 40, root), 1)
            self.assertEqual(cs.unpublished("tpcds", 40, root), 0)

    def test_the_committed_sidecar_is_the_bench_s_estimated_one(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = pathlib.Path(scratch)
            (root / "testdata" / "stats").mkdir(parents=True)
            self.assertIsNone(cs.committed_sidecar("tpcds", 40, root))
            (root / "testdata" / "stats" / "tpcds.sf40.hll.json").write_text("{}")
            self.assertEqual(cs.committed_sidecar("tpcds", 40, root),
                             root / "testdata" / "stats" / "tpcds.sf40.hll.json")


if __name__ == "__main__":
    unittest.main()
