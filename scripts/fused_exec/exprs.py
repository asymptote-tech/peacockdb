"""The engine's expressions as polars expressions, with DataFusion's types and values.

A frame names its columns by position, `c0`, `c1`, …, so that a schema may hold one name twice. A
join filter reads the build columns and then the probe columns of one frame. The plan text prints a
literal without its type: the literal takes the type of what it meets, as the engine's own reader
does (`engine_ir.py`). An integer literal beside a decimal is an Int64.

Decimal arithmetic follows arrow's kernels, which DataFusion calls. `+` and `-` keep the larger
scale, and `*` adds the scales. `/` gives the left scale plus 4, and truncates.
"""

import datetime
import decimal
import re
from dataclasses import dataclass

import polars as pl

from engine_types import (MAX_PRECISION, EngineType, as_decimal, decimal_type, parse_type,
                          wider_integer)
from scripts.exec_model.plans import engine_expr as E

BOOLEAN = parse_type("Boolean")
INT64 = parse_type("Int64")
INT32 = parse_type("Int32")
FLOAT64 = parse_type("Float64")
UTF8 = parse_type("Utf8")
DATE32 = parse_type("Date32")
#: The type of a NULL literal that nothing beside it types; any other type takes it.
NULL = EngineType("Null", "null", pl.Null, 1)
_COMPARE = {"=": "eq", "!=": "ne", "<": "lt", "<=": "le", ">": "gt", ">=": "ge"}
_DATE = re.compile(r"\d{4}-\d{2}-\d{2}")
_INTEGER = re.compile(r"-?\d+")
_FRACTION = re.compile(r"-?(\d*)\.(\d+)")
_PARTS = {"year": "year", "month": "month", "day": "day", "quarter": "quarter", "week": "week",
          "dow": "weekday", "hour": "hour", "minute": "minute"}


@dataclass(frozen=True)
class Typed:
    expr: pl.Expr
    type: EngineType


class Scope:
    """The columns that an expression reads, by position. A join filter has two sides: `build`
    columns come first in the frame, then the `probe` columns."""

    def __init__(self, columns, build=None):
        self.columns = list(columns)
        self.build = build

    def column(self, ref):
        at = ref.index
        if ref.side == "probe":
            at += self.build
        elif ref.side is None and self.build is not None:
            raise ValueError(f"`{ref.name}@{ref.index}` names no side in a join filter")
        if at >= len(self.columns) or self.columns[at][0] != ref.name:
            have = self.columns[at][0] if at < len(self.columns) else "nothing"
            raise ValueError(f"`{ref.name}@{ref.index}` is `{have}` in the input")
        return Typed(pl.col(f"c{at}"), self.columns[at][1])


def frame_name(at):
    return f"c{at}"


#: The boolean column of a batch under a mask filter: false for a row that the mask hides.
MASK = "__mask"


def compile_text(text, scope, want=None):
    return compile_expr(E.parse_expr(text), scope, want)


def compile_expr(expr, scope, want=None):
    if isinstance(expr, E.ColumnRef):
        return scope.column(expr)
    if isinstance(expr, E.Literal):
        return literal(expr.text, want)
    if isinstance(expr, E.Binary):
        return _binary(expr, scope, want)
    if isinstance(expr, E.Unary):
        return _unary(expr, scope, want)
    if isinstance(expr, E.Cast):
        return convert(compile_expr(expr.expr, scope), parse_type(expr.target))
    if isinstance(expr, E.Like):
        return _like(expr, scope)
    if isinstance(expr, E.Case):
        return _case(expr, scope, want)
    if isinstance(expr, E.ScalarFunction):
        return _function(expr, scope, want)
    raise ValueError(f"the executor has no expression {expr!r}")


def _int128(value):
    return pl.lit(value, dtype=pl.Int128)


def _literal_type(text):
    if _INTEGER.fullmatch(text):
        return INT64
    found = _FRACTION.fullmatch(text)
    if found:
        digits = len((found[1] + found[2]).lstrip("0")) or 1
        return decimal_type(max(digits, len(found[2])), len(found[2]))
    if _DATE.fullmatch(text):
        return DATE32
    if text in ("true", "false"):
        return BOOLEAN
    return UTF8


def literal(text, want=None):
    """A literal of the type `want`, else of the type its text has. A decimal literal with more
    digits than the scale of `want` keeps its own scale."""
    if text == "NULL":
        t = want or NULL
        return Typed(pl.lit(None, dtype=t.polars), t)
    t = want or _literal_type(text)
    if t.kind == "decimal":
        value = decimal.Decimal(text)
        own = max(-value.as_tuple().exponent, 0)
        if own > t.scale:
            t = decimal_type(max(t.precision, own + 1), own)
        return Typed(_int128(int(value.scaleb(t.scale))), t)
    if t.kind == "integer":
        if not _INTEGER.fullmatch(text):
            return literal(text, _literal_type(text))
        return Typed(pl.lit(int(text), dtype=t.polars), t)
    if t.kind == "float":
        return Typed(pl.lit(float(text), dtype=pl.Float64), FLOAT64)
    if t.kind == "date":
        return Typed(pl.lit(datetime.date.fromisoformat(text), dtype=pl.Date), DATE32)
    if t.kind == "boolean":
        return Typed(pl.lit({"true": True, "false": False}[text]), BOOLEAN)
    return Typed(pl.lit(text, dtype=pl.String), UTF8)


def _pair(left, right, scope, want=None):
    """Both operands, a literal typed by the other side."""
    if isinstance(left, E.Literal) and not isinstance(right, E.Literal):
        b = compile_expr(right, scope, want)
        return literal(left.text, _beside(left.text, b.type)), b
    a = compile_expr(left, scope, want)
    if isinstance(right, E.Literal):
        return a, literal(right.text, _beside(right.text, a.type))
    return a, compile_expr(right, scope, want)


def _beside(text, t):
    """The type of a literal beside a value of type `t`."""
    if text == "NULL":
        return t
    if t.kind == "decimal" and _INTEGER.fullmatch(text):
        return INT64
    if t.kind == "decimal" and _FRACTION.fullmatch(text):
        return _literal_type(text)
    if t.kind == "integer" and _FRACTION.fullmatch(text):
        return _literal_type(text)
    return t


def _binary(expr, scope, want):
    if expr.op in ("AND", "OR"):
        return _connective(expr, scope)
    if expr.op in _COMPARE:
        a, b = _pair(expr.left, expr.right, scope)
        a, b = _comparable(a, b)
        return Typed(getattr(a.expr, _COMPARE[expr.op])(b.expr), BOOLEAN)
    if expr.op in ("+", "-", "*", "/", "%"):
        a, b = _pair(expr.left, expr.right, scope, want if want and want.kind != "decimal" else None)
        return arithmetic(expr.op, a, b)
    raise ValueError(f"the executor has no operator `{expr.op}`")


def _connective(expr, scope):
    # An IN list is a chain of hundreds of ORs (tpcds q8): flattened, not recursed.
    operands, pending = [], [expr]
    while pending:
        item = pending.pop()
        if isinstance(item, E.Binary) and item.op == expr.op:
            pending += [item.right, item.left]
        else:
            operands.append(compile_expr(item, scope, BOOLEAN).expr)
    fold = pl.all_horizontal if expr.op == "AND" else pl.any_horizontal
    return Typed(fold(operands), BOOLEAN)


def _comparable(a, b):
    """Two operands of a comparison in one representation."""
    kinds = {a.type.kind, b.type.kind}
    if "float" in kinds:
        return convert(a, FLOAT64), convert(b, FLOAT64)
    if "decimal" in kinds:
        scale = max(as_decimal(a.type).scale, as_decimal(b.type).scale)
        return _rescaled(a, scale), _rescaled(b, scale)
    return a, b


def _raw(typed):
    """The unscaled Int128 of an integer or decimal operand, and its decimal type."""
    t = as_decimal(typed.type)
    expr = typed.expr if typed.type.kind == "decimal" else typed.expr.cast(pl.Int128)
    return expr, t


def _rescaled(typed, scale):
    expr, t = _raw(typed)
    if scale > t.scale:
        expr = expr * _int128(10 ** (scale - t.scale))
    elif scale < t.scale:
        expr = _round_division(expr, 10 ** (t.scale - scale))
    return Typed(expr, decimal_type(t.precision - t.scale + scale, scale))


def _truncated(x, y):
    return (x.abs() // y.abs()) * x.sign() * y.sign()


def _round_division(x, power):
    """`x / power`, a half rounded away from zero, as arrow rescales a decimal."""
    whole = _truncated(x, _int128(power))
    rest = x - whole * _int128(power)
    return pl.when(rest.abs() * _int128(2) >= _int128(power)).then(whole + x.sign()).otherwise(whole)


def arithmetic(op, a, b):
    kinds = {a.type.kind, b.type.kind}
    if "float" in kinds:
        if op == "%":
            raise ValueError("the executor has no `%` of floats")
        x, y = convert(a, FLOAT64).expr, convert(b, FLOAT64).expr
        out = {"+": x + y, "-": x - y, "*": x * y, "/": quotient(x, y)}
        return Typed(out[op], FLOAT64)
    if "decimal" in kinds:
        return _decimal_arithmetic(op, a, b)
    if kinds == {"integer"}:
        t = wider_integer(a.type, b.type)
        x, y = a.expr.cast(t.polars), b.expr.cast(t.polars)
        out = {"+": x + y, "-": x - y, "*": x * y, "/": _truncated(x, y),
               "%": x - _truncated(x, y) * y}
        return Typed(out[op].cast(t.polars), t)
    raise ValueError(f"the executor has no `{op}` over {a.type.text} and {b.type.text}")


def _decimal_arithmetic(op, a, b):
    (x, ta), (y, tb) = _raw(a), _raw(b)
    (pa, sa), (pb, sb) = (ta.precision, ta.scale), (tb.precision, tb.scale)
    if op in "+-%":
        s = max(sa, sb)
        x, y = _rescaled(a, s).expr, _rescaled(b, s).expr
        if op == "%":
            return Typed(x - _truncated(x, y) * y, decimal_type(min(pa - sa, pb - sb) + s, s))
        return Typed(x + y if op == "+" else x - y, decimal_type(max(pa - sa, pb - sb) + s + 1, s))
    if op == "*":
        return Typed(x * y, decimal_type(pa + pb + 1, sa + sb))
    s = min(sa + 4, MAX_PRECISION)
    power = s - sa + sb
    if power >= 0:
        out = _truncated(x * _int128(10 ** power), y)
    else:
        out = _truncated(x, y * _int128(10 ** -power))
    return Typed(out, decimal_type(pa - sa + sb + s, s))


def quotient(x, y):
    """`x / y` of two Float64 expressions, rounded once, as arrow divides. Polars divides a column
    by a scalar through the scalar's reciprocal, which can miss by an ulp. Two columns of one length
    divide element by element."""
    return pl.struct(x.alias("x"), y.alias("y")).map_batches(
        lambda s: s.struct.field("x") / s.struct.field("y"), pl.Float64, is_elementwise=True)


def convert(typed, target):
    """`typed` as a value of `target`, by arrow's casts."""
    source = typed.type
    if source.text == target.text:
        return typed
    if source.kind == "null":
        return Typed(pl.lit(None, dtype=target.polars), target)
    if target.kind == "decimal":
        if source.kind == "float":
            power = float(10 ** target.scale)
            raw = (typed.expr * power).round(0, mode="half_away_from_zero").cast(pl.Int128)
            return Typed(raw, target)
        return Typed(_rescaled(typed, target.scale).expr, target)
    if source.kind == "decimal":
        if target.kind == "float":
            return Typed(quotient(typed.expr.cast(pl.Float64), pl.lit(float(10 ** source.scale))),
                         target)
        if target.kind == "integer":
            whole = _truncated(typed.expr, _int128(10 ** source.scale))
            return Typed(whole.cast(target.polars), target)
        if target.kind == "string":
            raise ValueError("the executor has no cast from a decimal to a string")
    if source.kind == "float" and target.kind == "integer":
        return Typed(typed.expr.cast(target.polars, strict=False), target)
    return Typed(typed.expr.cast(target.polars), target)


def _unary(expr, scope, want):
    if expr.op == "NOT":
        return Typed(~compile_expr(expr.arg, scope, BOOLEAN).expr, BOOLEAN)
    if expr.op == "IS NULL":
        return Typed(compile_expr(expr.arg, scope).expr.is_null(), BOOLEAN)
    if expr.op == "IS NOT NULL":
        return Typed(compile_expr(expr.arg, scope).expr.is_not_null(), BOOLEAN)
    if expr.op == "-":
        typed = compile_expr(expr.arg, scope, want)
        return Typed(-typed.expr, typed.type)
    raise ValueError(f"the executor has no unary `{expr.op}`")


def like_pattern(pattern):
    """A LIKE pattern as an anchored regular expression: `%` any text, `_` one character."""
    out = []
    for ch in pattern:
        out.append(".*" if ch == "%" else "." if ch == "_" else re.escape(ch))
    return "(?s)^" + "".join(out) + "$"


def _like(expr, scope):
    if expr.case_insensitive or not isinstance(expr.pattern, E.Literal):
        raise ValueError("the executor has LIKE with a literal pattern only")
    value = compile_expr(expr.expr, scope, UTF8).expr
    found = value.str.contains(like_pattern(expr.pattern.text))
    return Typed(~found if expr.negated else found, BOOLEAN)


def common_type(types):
    """The type that each of `types` becomes in a CASE, a coalesce or a union."""
    typed = [t for t in types if t.kind != "null"]
    if not typed:
        return types[0]
    types = typed
    kinds = {t.kind for t in types}
    if len(kinds) == 1 and kinds != {"decimal", "integer"} and len({t.text for t in types}) == 1:
        return types[0]
    if "float" in kinds:
        return FLOAT64
    if kinds <= {"decimal", "integer"} and "decimal" in kinds:
        decimals = [as_decimal(t) for t in types]
        scale = max(t.scale for t in decimals)
        return decimal_type(max(t.precision - t.scale for t in decimals) + scale, scale)
    if kinds == {"integer"}:
        out = types[0]
        for t in types[1:]:
            out = wider_integer(out, t)
        return out
    raise ValueError(f"no common type of {[t.text for t in types]}")


def _alike(items, scope, want):
    """Values that one column holds: the literals typed by the others, all of one type."""
    typed = {i: compile_expr(e, scope, want) for i, e in enumerate(items)
             if not isinstance(e, E.Literal)}
    known = list(typed.values())
    t = common_type([x.type for x in known]) if known else want
    for i, e in enumerate(items):
        if i not in typed:
            typed[i] = literal(e.text, _beside(e.text, t) if t else None)
    t = common_type([typed[i].type for i in range(len(items))])
    return [convert(typed[i], t) for i in range(len(items))], t


def _case(expr, scope, want):
    results = [then for _, then in expr.when_then]
    results.append(expr.otherwise if expr.otherwise is not None else E.Literal("NULL"))
    values, t = _alike(results, scope, want)
    if expr.comparand is None:
        conditions = [compile_expr(w, scope, BOOLEAN).expr for w, _ in expr.when_then]
    else:
        compared = []
        for w, _ in expr.when_then:
            a, b = _comparable(*_pair(expr.comparand, w, scope))
            compared.append(a.expr.eq(b.expr))
        conditions = compared
    chain = pl.when(conditions[0]).then(values[0].expr)
    for condition, value in zip(conditions[1:], values[1:-1]):
        chain = chain.when(condition).then(value.expr)
    return Typed(chain.otherwise(values[-1].expr), t)


def _integer_argument(arg):
    if not isinstance(arg, E.Literal) or not _INTEGER.fullmatch(arg.text):
        raise ValueError(f"`{arg}` where the executor takes a literal integer")
    return int(arg.text)


def _function(expr, scope, want):
    name, args = expr.name, expr.args
    if name == "substr" and len(args) == 3:
        value = compile_expr(args[0], scope, UTF8).expr
        start, length = _integer_argument(args[1]), _integer_argument(args[2])
        if start < 1:
            start, length = 1, max(length + start - 1, 0)
        return Typed(value.str.slice(start - 1, length), UTF8)
    if name == "round" and len(args) in (1, 2):
        places = _integer_argument(args[1]) if len(args) == 2 else 0
        value = compile_expr(args[0], scope)
        if value.type.kind == "decimal":
            down = _rescaled(value, min(places, value.type.scale))
            return convert(down, value.type)
        return Typed(convert(value, FLOAT64).expr.round(places, mode="half_away_from_zero"), FLOAT64)
    if name == "coalesce":
        values, t = _alike(args, scope, want)
        return Typed(pl.coalesce([v.expr for v in values]), t)
    if name == "concat":
        parts = [convert(compile_expr(a, scope, UTF8), UTF8).expr for a in args]
        return Typed(pl.concat_str(parts, ignore_nulls=True), UTF8)
    if name == "date_part" and len(args) == 2 and isinstance(args[0], E.Literal):
        part = args[0].text.lower()
        value = compile_expr(args[1], scope, DATE32).expr
        return Typed(getattr(value.dt, _PARTS[part])().cast(pl.Int32), INT32)
    if name in ("upper", "lower") and len(args) == 1:
        value = compile_expr(args[0], scope, UTF8).expr
        return Typed(value.str.to_uppercase() if name == "upper" else value.str.to_lowercase(), UTF8)
    if name == "sqrt" and len(args) == 1:
        return Typed(convert(compile_expr(args[0], scope), FLOAT64).expr.sqrt(), FLOAT64)
    raise ValueError(f"the executor has no function `{name}` of {len(args)} arguments")
