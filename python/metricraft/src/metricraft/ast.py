"""Immutable, node-local field records returned by QueryBuilder.fields()."""
import json
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Mapping, Optional, Tuple, Union

if TYPE_CHECKING:
    from .builder.query_builder import QueryBuilder

Text = Union[str, bytes]


@dataclass(frozen=True)
class Matcher:
    label: Text
    operator: str
    value: Text


@dataclass(frozen=True)
class Selector:
    metric: str
    matchers: Tuple[Matcher, ...]


@dataclass(frozen=True)
class Number:
    value: float
    literal: Optional[str] = None


@dataclass(frozen=True)
class String:
    value: Text


@dataclass(frozen=True)
class Function:
    name: str


@dataclass(frozen=True)
class Unary:
    operator: str


@dataclass(frozen=True)
class Modifier:
    """Grouping or matching labels. Parameter indexes point to symbolic labels."""
    kind: str
    labels: Tuple[str, ...]
    parameter_indexes: Tuple[int, ...] = ()


@dataclass(frozen=True)
class Aggregate:
    name: str
    grouping: Optional[Modifier]


@dataclass(frozen=True)
class Binary:
    operator: str
    return_bool: bool
    matching: Optional[Modifier]
    grouping: Optional[Modifier]
    copy_all: bool
    prefix: Optional[str]
    prefix_expression: bool
    fill: Optional[float]
    fill_left: Optional[float]
    fill_right: Optional[float]


@dataclass(frozen=True)
class Time:
    """A literal range, offset, at or duration field."""
    kind: str
    value: str


@dataclass(frozen=True)
class Subquery:
    window: str
    step: str
    direct: bool
    window_reference: bool
    step_reference: bool


@dataclass(frozen=True)
class ComputedMatcher:
    label: str
    operator: str


@dataclass(frozen=True)
class AggregateLimit:
    limit: int


@dataclass(frozen=True)
class With:
    bindings: Tuple[str, ...]


@dataclass(frozen=True)
class Definition:
    parameters: Tuple[str, ...]


@dataclass(frozen=True)
class Reference:
    name: str
    called: bool
    grouping: Optional[Modifier] = None
    limit: Optional[int] = None


Fields = Union[Selector, Number, String, Function, Unary, Aggregate, Binary, Time,
               Subquery, ComputedMatcher, AggregateLimit, With, Definition, Reference, None]


def _text(data, key) -> Text:
    return data[key] if key in data else bytes.fromhex(data[key + "_hex"])


def _modifier(data, key="grouping") -> Optional[Modifier]:
    value = data.get(key)
    if value is None:
        return None
    if isinstance(value, dict):
        kind, labels = value["kind"], value["labels"]
    else:
        kind, labels = ("without" if data["without"] else "by"), value
    return Modifier(kind, tuple(labels), tuple(data.get(key + "_parameters", ())))


def _decode(payload: str) -> Fields:
    # Preserve the sign of a native negative zero even when formatted as -0.
    data = json.loads(payload, parse_int=lambda s: -0.0 if s == "-0" else int(s))
    kind = data["kind"]
    if kind == "selector":
        return Selector(data["metric"], tuple(
            Matcher(_text(m, "label"), m["op"], _text(m, "value")) for m in data["matchers"]
        ))
    if kind == "number":
        return Number(float(data["value"]), data.get("literal"))
    if kind == "string":
        return String(_text(data, "value"))
    if kind == "function":
        return Function(data["value"])
    if kind == "unary":
        return Unary(data["value"])
    if kind == "aggregate":
        return Aggregate(data["name"], _modifier(data))
    if kind == "binary":
        return Binary(
            data["operator"], data["bool"], _modifier(data, "matching"), _modifier(data),
            data.get("copy_all", False), data.get("prefix"), data.get("prefix_expression", False),
            *(float(data[k]) if k in data else None for k in ("fill", "fill_left", "fill_right")),
        )
    if kind in ("range", "offset", "at", "duration"):
        return Time(kind, data["literal"] if kind == "duration" else data["value"])
    if kind == "subquery":
        return Subquery(data["window"], data["step"], data["direct"],
                        data["window_reference"], data["step_reference"])
    if kind == "computed_matcher":
        return ComputedMatcher(data["label"], data["operator"])
    if kind == "aggregate_limit":
        return AggregateLimit(data["limit"])
    if kind == "template":
        if "bindings" in data:
            return With(tuple(data["bindings"]))
        if "parameters" in data:
            return Definition(tuple(data["parameters"]))
        return Reference(data["name"], data["called"], _modifier(data), data.get("limit"))
    return None


Path = Tuple[int, ...]


@dataclass(frozen=True)
class Binding:
    """Path to a WITH value or function. A parameter also has its zero-based slot."""
    name: str
    path: Path
    parameter_index: Optional[int] = None


@dataclass(frozen=True, eq=False)
class _Scope:
    outer: Optional["_Scope"]
    owner: Path
    indexes: Mapping[str, int]
    visible: int
    role: str


@dataclass(frozen=True, eq=False)
class Occurrence:
    """A location in the original tree, with its lexical environment."""
    node: "QueryBuilder"
    path: Path
    parent: Optional["QueryBuilder"]
    _scope: Optional[_Scope] = field(repr=False)

    def lookup(self, name: str) -> Optional[Binding]:
        """Resolve a lexical name at this occurrence, nearest declaration first."""
        return self._lookup(name, False)

    def _lookup(self, name: str, called: bool) -> Optional[Binding]:
        scope = self._scope
        while scope is not None:
            i = scope.indexes.get(name)
            if i is not None and i < scope.visible:
                if scope.role == "with":
                    return Binding(name, scope.owner + (i,))
                if not called:
                    return Binding(name, scope.owner, i)
                if scope.role == "typed_parameters":
                    return None  # Native validation rejects calls to typed parameters.
                # Calls in builder templates skip untyped parameter frames.
            scope = scope.outer
        return None

    @property
    def binding(self) -> Optional[Binding]:
        """Lexical declaration for an explicit reference, if visible from this root."""
        from . import _native_editing
        role = _native_editing.template_role(self.node)
        if role not in ("call", "value"):
            return None
        name = json.loads(_native_editing.node_info(self.node._editing_handle(), 3))
        return self._lookup(name, role == "call")
