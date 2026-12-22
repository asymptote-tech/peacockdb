"""`exprs.py`: the engine's expressions as polars expressions, with DataFusion's types and values."""

import datetime
import decimal

import polars as pl

import support  # noqa: F401
from engine_types import parse_type, value_of
from exprs import Scope, compile_text
from harness import main, raises

D = decimal.Decimal
#: (name, type, values) per column of the input.
INPUT = [
    ("price", "Decimal128(15,2)", [D("10.25"), D("-3.10"), None, D("7.00")]),
    ("disc", "Decimal128(15,2)", [D("0.05"), D("0.10"), D("0.00"), None]),
    ("n", "Int64", [7, -7, None, 0]),
    ("m", "Int32", [2, 2, 3, None]),
    ("s", "Utf8", ["abcdef", "xyz", None, "%lit"]),
    ("d", "Date32", [datetime.date(1995, 3, 15), datetime.date(1996, 1, 1), None,
                     datetime.date(1995, 3, 14)]),
    ("f", "Float64", [2.5, -2.5, 0.125, None]),
]


def frame():
    columns = {}
    for at, (_, text, values) in enumerate(INPUT):
        t = parse_type(text)
        if t.kind == "decimal":
            values = [None if v is None else int(v.scaleb(t.scale)) for v in values]
        columns[f"c{at}"] = pl.Series(values, dtype=t.polars)
    return pl.DataFrame(columns)


def scope():
    return Scope([(name, parse_type(text)) for name, text, _ in INPUT])


def evaluate(text):
    typed = compile_text(text, scope())
    raw = frame().select(typed.expr.alias("out"))["out"].to_list()
    return typed.type.text, [value_of(typed.type, v) for v in raw]


def test_a_product_of_decimals_keeps_every_digit():
    assert evaluate("price@0 * (1 - disc@1)") == \
        ("Decimal128(38,4)", [D("9.7375"), D("-2.7900"), None, None])


def test_a_sum_of_decimals_aligns_the_scales():
    assert evaluate("price@0 + CAST(n@2 AS Decimal128(20,0))") == \
        ("Decimal128(23,2)", [D("17.25"), D("-10.10"), None, D("7.00")])


def test_a_decimal_division_truncates_at_its_scale():
    typed, values = evaluate("price@0 / CAST(m@3 AS Decimal128(10,0))")
    assert typed == "Decimal128(19,6)"
    assert values[:2] == [D("5.125000"), D("-1.550000")]
    assert evaluate("disc@1 / CAST(m@3 AS Decimal128(10,0))")[1][:2] == [D("0.025000"), D("0.050000")]
    assert evaluate("CAST(n@2 AS Decimal128(20,0)) / CAST(m@3 AS Decimal128(10,0))")[1][:2] == \
        [D("3.5000"), D("-3.5000")]


def test_a_decimal_compares_with_a_literal_at_its_own_scale():
    assert evaluate("disc@1 >= 0.05")[1] == [True, True, False, None]


def test_integer_division_truncates_toward_zero():
    assert evaluate("n@2 / 2") == ("Int64", [3, -3, None, 0])
    assert evaluate("n@2 % 2")[1] == [1, -1, None, 0]


def test_round_takes_a_half_away_from_zero():
    assert evaluate("round(f@6)")[1] == [3.0, -3.0, 0.0, None]
    assert evaluate("round(f@6, 2)")[1] == [2.5, -2.5, 0.13, None]


def test_a_cast_to_a_smaller_scale_rounds_a_half_away_from_zero():
    assert evaluate("CAST(price@0 AS Decimal128(15,1))")[1] == [D("10.3"), D("-3.1"), None, D("7.0")]


def test_a_decimal_becomes_a_float_by_its_value():
    assert evaluate("CAST(price@0 AS Float64)")[1] == [10.25, -3.1, None, 7.0]


def test_a_float_divided_by_a_literal_is_rounded_once():
    # Polars divides by a scalar through its reciprocal: 7 * (1 / 3) is 2.333333333333333.
    assert evaluate("CAST(n@2 AS Float64) / 3")[1] == [7 / 3, -7 / 3, None, 0.0]


def test_a_remainder_of_floats_is_refused():
    # No recorded tree has one, and arrow's NaN for a zero divisor has no polars form here.
    with raises(ValueError, match="no `%` of floats"):
        compile_text("f@6 % 2", scope())


def test_a_decimal_becomes_the_float_nearest_its_value():
    # 35 * 0.01 is 0.35000000000000003.
    assert evaluate("CAST(CAST(n@2 AS Decimal128(20,0)) * 0.05 AS Float64)")[1] == \
        [0.35, -0.35, None, 0.0]


def test_like_with_several_wildcards_and_an_underscore():
    assert evaluate("s@4 LIKE a%d%f")[1] == [True, False, None, False]
    assert evaluate("s@4 NOT LIKE x_z")[1] == [True, False, None, True]


def test_substr_counts_from_one():
    assert evaluate("substr(s@4, 2, 3)")[1] == ["bcd", "yz", None, "lit"]
    assert evaluate("substr(s@4, 0, 3)")[1] == ["ab", "xy", None, "%l"]


def test_case_without_else_gives_null():
    assert evaluate("CASE WHEN n@2 > 0 THEN s@4 END")[1] == ["abcdef", None, None, None]
    assert evaluate("CASE m@3 WHEN 2 THEN 1 ELSE 0 END")[1] == [1, 1, 0, 0]


def test_coalesce_concat_and_null_tests():
    assert evaluate("coalesce(n@2, 99)")[1] == [7, -7, 99, 0]
    assert evaluate("concat(s@4, z)")[1] == ["abcdefz", "xyzz", "z", "%litz"]
    assert evaluate("n@2 IS NULL")[1] == [False, False, True, False]


def test_or_and_and_follow_three_valued_logic():
    assert evaluate("(n@2 > 0) OR (m@3 = 3)")[1] == [True, False, True, None]
    assert evaluate("(n@2 > 0) AND (m@3 = 3)")[1] == [False, False, None, False]


def test_a_date_compares_with_a_date_literal():
    assert evaluate("d@5 < 1995-03-15")[1] == [False, False, None, True]


def test_a_reference_must_name_its_column():
    with raises(ValueError, match="disc@0"):
        compile_text("disc@0 > 1", scope())



def test_a_reference_past_the_input_is_refused():
    with raises(ValueError, match="`x@9` is `nothing` in the input"):
        compile_text("x@9 > 1", scope())


def test_like_with_a_pattern_that_is_no_literal_is_refused():
    with raises(ValueError, match="LIKE with a literal pattern only"):
        compile_text("s@4 LIKE s@4", scope())


def test_a_cast_of_a_decimal_to_a_string_is_refused():
    with raises(ValueError, match="no cast from a decimal to a string"):
        compile_text("CAST(price@0 AS Utf8)", scope())


def test_substr_with_a_column_for_its_start_is_refused():
    with raises(ValueError, match="where the executor takes a literal integer"):
        compile_text("substr(s@4, n@2, 2)", scope())


def test_an_unknown_function_is_refused():
    with raises(ValueError, match="no function `nosuch` of 1 arguments"):
        compile_text("nosuch(n@2)", scope())


if __name__ == "__main__":
    raise SystemExit(main(globals()))
