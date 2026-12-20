"""The columns that a plan node gives: for each, its base column in a table, and if it can be null."""

import re
from dataclasses import dataclass, replace

#: Every column of TPC-H: its specification's schema declares all of them not null.
_TPCH = ("c_custkey c_name c_address c_nationkey c_phone c_acctbal c_mktsegment c_comment "
                  "l_orderkey l_partkey l_suppkey l_linenumber l_quantity l_extendedprice l_discount "
                  "l_tax l_returnflag l_linestatus l_shipdate l_commitdate l_receiptdate "
                  "l_shipinstruct l_shipmode l_comment n_nationkey n_name n_regionkey n_comment "
                  "o_orderkey o_custkey o_orderstatus o_totalprice o_orderdate o_orderpriority "
                  "o_clerk o_shippriority o_comment p_partkey p_name p_mfgr p_brand p_type p_size "
                  "p_container p_retailprice p_comment ps_partkey ps_suppkey ps_availqty "
                  "ps_supplycost ps_comment r_regionkey r_name r_comment s_suppkey s_name s_address "
                  "s_nationkey s_phone s_acctbal s_comment")

#: The columns that the TPC-DS specification marks `N` under "NULLs": the primary keys, and the
#: business key of each dimension.
_TPCDS = ("ss_item_sk ss_ticket_number sr_item_sk sr_ticket_number cs_item_sk cs_order_number "
          "cr_item_sk cr_order_number ws_item_sk ws_order_number wr_item_sk wr_order_number "
          "inv_date_sk inv_item_sk inv_warehouse_sk s_store_sk s_store_id cc_call_center_sk "
          "cc_call_center_id cp_catalog_page_sk cp_catalog_page_id web_site_sk web_site_id "
          "wp_web_page_sk wp_web_page_id w_warehouse_sk w_warehouse_id c_customer_sk c_customer_id "
          "ca_address_sk ca_address_id cd_demo_sk d_date_sk d_date_id hd_demo_sk i_item_sk "
          "i_item_id ib_income_band_sk p_promo_sk p_promo_id r_reason_sk r_reason_id "
          "sm_ship_mode_sk sm_ship_mode_id t_time_sk t_time_id")

#: ClickBench adds none: the schema of its file declares every column optional.
NOT_NULL = frozenset((_TPCH + " " + _TPCDS).split())

_REFERENCE = re.compile(r"(.*)@(\d+)", re.S)
#: Which sides of a join give rows, and which of them the join can fill with nulls.
_SIDES = {"Inner": ("build", "probe"), "Left": ("build", "probe"), "Right": ("build", "probe"),
          "Full": ("build", "probe"), "LeftSemi": ("build",), "LeftAnti": ("build",),
          "LeftMark": ("build", "mark"), "RightSemi": ("probe",), "RightAnti": ("probe",)}
_FILLED = {"Left": ("probe",), "Right": ("build",), "Full": ("build", "probe")}


@dataclass(frozen=True)
class Column:
    name: str
    base: str | None
    nullable: bool


def alias_of(item):
    """`(expression, name)` of an item that can have ` as <name>`. A name with a space is in
    backticks. So the alias is what follows the last ` as ` before a plain or a quoted name."""
    found = re.fullmatch(r"(.*) as (`[^`]*`|[^`]*)", item, re.S)
    return (found[1], found[2].strip("`")) if found else (item, None)


def _picked(item, columns):
    """The column that `item` gives over `columns`. An expression has no base column."""
    expression, alias = alias_of(item)
    found = _REFERENCE.fullmatch(expression)
    if found and int(found[2]) < len(columns):
        column = columns[int(found[2])]
        if column.name == found[1].strip("`"):
            return replace(column, name=alias) if alias else column
    return Column(alias or expression, None, True)


def joined_columns(node):
    """What a join gives before its own projection."""
    kind = node.fields.get("join_type", "Inner")
    build, probe = (output_columns(child) for child in node.children)
    sides = {"build": build, "probe": probe, "mark": [Column("mark", None, False)]}
    filled = _FILLED.get(kind, ())
    return [replace(c, nullable=True) if side in filled else c
            for side in _SIDES[kind] for c in sides[side]]


def _group_key(item, columns):
    """A group key is always a plain reference. Its name can differ from the input's, where the
    planner named the argument of a DISTINCT, so the place decides."""
    name, place = _REFERENCE.fullmatch(item).groups()
    return replace(columns[int(place)], name=name.strip("`"))


def _aggregated(node, columns):
    keys = [_group_key(item, columns) for item in node.items("group_by")]
    if "grouping_sets" in node.fields:
        keys = [replace(c, nullable=True) for c in keys] + [Column("__grouping_id", None, False)]
    given = node.items("final") or [alias_of(item)[1] for item in node.items("aggs")]
    names = [alias_of(item)[1] or item.rpartition("@")[0] or item for item in given]
    return keys + [Column(name.strip("`"), None, True) for name in names]


def output_columns(node):
    if node.is_scan:
        return [Column(c, c, c not in NOT_NULL) for c in node.columns]
    if node.is_join:
        columns = joined_columns(node)
    elif node.kind == "GpuUnion":
        branches = [output_columns(child) for child in node.children]
        return [Column(cs[0].name, cs[0].base if len({c.base for c in cs}) == 1 else None,
                       any(c.nullable for c in cs)) for cs in zip(*branches)]
    else:
        columns = output_columns(node.children[0])
    if node.kind in ("GpuAggregate", "GpuAggregateBatches"):
        return _aggregated(node, columns)
    if node.kind == "GpuProject":
        return [_picked(item, columns) for item in node.items("exprs")]
    if "projection" in node.fields:
        return [_picked(item, columns) for item in node.items("projection")]
    return columns
