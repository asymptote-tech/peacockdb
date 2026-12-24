"""What a join keeps beside its build rows, as the engine counts it."""

from columns import output_columns

#: `needs_finish` of `src/plan/join.rs`.
HAS_FINISH = frozenset({"Left", "Full", "LeftSemi", "LeftAnti", "LeftMark"})
#: `width_on_device` of `src/plan/join.rs` for the keys of the recorded RightSemi and RightAnti
#: joins: 8 for INT64, 4 for DATE32, 16 for a string.
KEY_WIDTHS = {"l_orderkey": 8, "p_partkey": 8, "s_suppkey": 8, "d_week_seq": 8, "d_date": 4,
              "i_brand_id": 8, "i_class_id": 8, "i_category_id": 8, "i_manufact_id": 8,
              "i_item_id": 16, "c_last_name": 16, "c_first_name": 16}


def session_bytes(join_type, keyed, distinct_key_width, rows):
    """`session_bytes` of `src/plan/join.rs`."""
    table = 16 * rows if keyed else 0
    distinct = distinct_key_width * rows if join_type in ("RightSemi", "RightAnti") else 0
    matched = rows if join_type in HAS_FINISH else 0
    return table + distinct + matched


def build_bytes(join):
    """The build rows of `join` and its session, for as long as a probe reads them."""
    kind, build = join.fields.get("join_type", "Inner"), join.children[0]
    keyed, width = "on" in join.fields, 0
    if kind in ("RightSemi", "RightAnti"):
        if "filter" in join.fields:
            raise ValueError(f"{join.query}: a {kind} join with a residual has no key width here")
        columns = output_columns(build)
        places = [int(pair.strip("()").split(", ")[0].rpartition("@")[2]) for pair in join.items("on")]
        width = sum(KEY_WIDTHS[columns[p].base] for p in places)
    return build.bytes + session_bytes(kind, keyed, width, build.rows)
