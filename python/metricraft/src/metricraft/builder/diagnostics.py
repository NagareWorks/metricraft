"""Read-only native validation, graph inspection and source positions."""
from __future__ import annotations

from typing import Any, Dict, Iterable, Literal, NamedTuple, Optional, Tuple

from ._types import BuildMode
from .capabilities import QueryMode


class Diagnostic(NamedTuple):
    """One finding with an AST path (root = ()) or a half-open UTF-8 byte span."""

    code: str
    severity: Literal["error", "warning"]
    reason: str
    path: Optional[Tuple[int, ...]]
    span: Optional[Tuple[int, int]]


class DiagnosticMixin:
    """Read-only native validation, graph inspection and source positions."""

    __slots__ = ()

    @staticmethod
    def diagnose_query(
        source: str, mode: BuildMode = QueryMode.PROMQL, *,
        max_input_bytes: Optional[int] = None, max_tokens: Optional[int] = None,
        max_depth: Optional[int] = None, max_work: Optional[int] = None,
        max_output_bytes: Optional[int] = None, max_expanded_nodes: Optional[int] = None,
        experimental_functions: bool = False, features: Iterable[str] = (),
    ) -> Tuple[Diagnostic, ...]:
        """Check saved text without executing it. Query errors are returned as findings."""
        from .. import _native_diagnostics

        return _native_diagnostics.diagnose_query(
            source, 0 if QueryMode(mode) == QueryMode.PROMQL else 1,
            max_input_bytes, max_tokens, max_depth, max_work,
            max_output_bytes, max_expanded_nodes, experimental_functions, features,
        )

    def diagnose(
        self, mode: BuildMode = QueryMode.PROMQL, *,
        max_output_bytes: Optional[int] = None, max_expanded_nodes: Optional[int] = None,
        experimental_functions: bool = False, features: Iterable[str] = (),
    ) -> Tuple[Diagnostic, ...]:
        """Check this AST against the chosen dialect and return issues at its original paths."""
        if self._handle is None:
            raise ValueError("start with a from_* factory before diagnose()")
        from .. import _native_diagnostics

        return _native_diagnostics.diagnose(
            self._handle, 0 if QueryMode(mode) == QueryMode.PROMQL else 1,
            max_output_bytes, max_expanded_nodes, experimental_functions, features,
        )

    def validate(
        self, standard: Optional[str] = None, strict: bool = True, **build_options: Any
    ) -> str:
        """Return an empty string or native validation error; never bypass validation."""
        if strict is not True:
            raise ValueError("validation is always enabled; strict=False is not supported")
        if self._handle is None:
            raise ValueError("start with a from_* factory before validate()")
        mode = QueryMode.METRICSQL if standard is None else QueryMode(standard.lower())
        try:
            self.build(mode, **build_options)
        except ValueError as exc:
            return str(exc)
        return ""

    def _inspect(
        self,
        kind,
        *,
        mode=QueryMode.METRICSQL,
        max_output_bytes=None,
        max_items=None,
        experimental_functions=False,
        features=()
    ):
        if self._handle is None:
            raise ValueError("start with a from_* factory before diagnostics")
        from .. import _native

        selected = QueryMode(mode)
        return _native.inspect(self._handle, kind, 0 if selected == QueryMode.PROMQL else 1,
                               max_output_bytes, max_items, experimental_functions, features)

    def to_debug_json(
        self, *, max_output_bytes: Optional[int] = None, max_items: Optional[int] = None
    ) -> str:
        """Bounded JSON graph; shared nodes and matcher links are emitted once."""
        return self._inspect(0, max_output_bytes=max_output_bytes, max_items=max_items)

    debug = to_debug_json

    def analyze(
        self, *, max_output_bytes: Optional[int] = None, max_items: Optional[int] = None
    ) -> Dict[str, Any]:
        """Native structural summary and heuristics, counting unique shared nodes."""
        import json

        return json.loads(self._inspect(1, max_output_bytes=max_output_bytes, max_items=max_items))

    def debug_positions(
        self,
        *,
        mode: BuildMode = QueryMode.METRICSQL,
        max_output_bytes: Optional[int] = None,
        max_items: Optional[int] = None,
        experimental_functions: bool = False,
        features: Iterable[str] = ()
    ) -> str:
        """JSON source and UTF-8 byte spans for rendered expression occurrences."""
        return self._inspect(2, mode=mode, max_output_bytes=max_output_bytes,
                             max_items=max_items, experimental_functions=experimental_functions, features=features)

    def visualize_positions(self, source_code: str, **options: Any) -> str:
        """Return source/span JSON after verifying it describes this exact source."""
        import json

        if not isinstance(source_code, str):
            raise TypeError("source_code must be a string")
        result = self.debug_positions(**options)
        if json.loads(result)["source"] != source_code:
            raise ValueError("source_code must equal this expression's build output")
        return result
