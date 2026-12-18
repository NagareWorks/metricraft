"""Explicit query-text parsing; existing string arguments remain literal data."""
from __future__ import annotations

from typing import Iterable, Literal, Optional, Tuple, TYPE_CHECKING

from ._types import BuildMode
from .capabilities import QueryMode, vm_only

if TYPE_CHECKING:
    from .query_builder import QueryBuilder

ParseErrorKind = Literal["syntax", "validation", "dialect", "unsupported", "limit", "other"]


class ParseError(ValueError):
    """Native parse failure with an end-exclusive UTF-8 byte range, not character indexes."""

    kind: ParseErrorKind
    start: int
    end: int

    def __init__(self, message: str, kind: ParseErrorKind, start: int, end: int) -> None:
        super().__init__(message)
        self.kind = kind
        self.start = start
        self.end = end

    def __reduce__(self) -> Tuple[object, ...]:
        return type(self), (str(self), self.kind, self.start, self.end), self.__dict__


Validation = Literal["strict", "source"]


def _source_mode(mode: QueryMode, validation: Validation) -> bool:
    if validation not in ("strict", "source"):
        raise ValueError("validation must be 'strict' or 'source'")
    if validation == "source" and mode != QueryMode.METRICSQL:
        raise ValueError("source validation requires MetricsQL")
    return validation == "source"


class ParsingMixin:
    __slots__ = ()

    @classmethod
    def parse(
        cls, source: str, mode: BuildMode = QueryMode.PROMQL, *,
        max_input_bytes: Optional[int] = None, max_tokens: Optional[int] = None,
        max_depth: Optional[int] = None, max_work: Optional[int] = None,
        max_output_bytes: Optional[int] = None, max_expanded_nodes: Optional[int] = None,
        experimental_functions: bool = False, features: Iterable[str] = (),
        validation: Validation = "strict",
    ) -> QueryBuilder:
        """Parse supported PromQL/MetricsQL into an immutable native expression.

        MetricsQL accepts a documented subset with mode="metricsql". Comments and
        formatting are discarded. No raw-expression fallback or evaluation occurs.
        Positive budgets override native defaults: 1 MiB input/output, 100,000
        tokens/expanded nodes, depth 64 (maximum 128), and 1,000,000 work units.
        Features require explicit opt-in, just as with build(). The expression
        stores no default dialect. Use build("promql") for PromQL output.
        For MetricsQL editors validation="source" defers substitution capture,
        empty binding filter loss and ranking arity. Use render_source() to
        inspect the result. build() always performs strict validation.
        """
        from .. import _native_parsing

        selected = QueryMode(mode)
        handle = _native_parsing.parse(
            source, 0 if selected == QueryMode.PROMQL else 1,
            max_input_bytes, max_tokens, max_depth, max_work,
            max_output_bytes, max_expanded_nodes, experimental_functions, features,
            _source_mode(selected, validation),
        )
        return cls._from_handle(handle)

    @vm_only
    def render_source(
        self, *, max_output_bytes: Optional[int] = None, max_expanded_nodes: Optional[int] = None,
    ) -> str:
        """Render editable MetricsQL with its WITH definitions and filters intact.

        This normalizes formatting and can include execution errors. Use build()
        to apply the strict checks before handing a query to a client.
        """
        from .. import _native_source

        return _native_source.render(self._editing_handle(), max_output_bytes, max_expanded_nodes)

    @vm_only
    def resolve(
        self, *, max_work: Optional[int] = None, max_output_bytes: Optional[int] = None,
        max_expanded_nodes: Optional[int] = None,
    ) -> QueryBuilder:
        """Expand explicit MetricsQL WITH bindings in a new, strictly checked tree.

        VM substitutions may rebind names or drop filters on empty bindings.
        Inspect the source with render_source() before deciding to use the result.
        The original tree stays editable and unchanged subtrees share storage.
        """
        from .. import _native_source

        handle = _native_source.resolve(
            self._editing_handle(), max_work, max_output_bytes, max_expanded_nodes,
        )
        return self._from_handle(handle)
