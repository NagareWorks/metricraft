"""Read-only rule snapshots. The caller supplies YAML, never a file handle."""
from __future__ import annotations

from typing import Iterable, Literal, NamedTuple, Optional, Tuple

from .builder import Diagnostic, QueryMode
from .builder._types import BuildMode


class Rule(NamedTuple):
    kind: Literal["alert", "record"]
    name: str
    expr: str
    diagnostics: Tuple[Diagnostic, ...]


class RuleGroup(NamedTuple):
    name: str
    rules: Tuple[Rule, ...]


class RuleFile(NamedTuple):
    path: str
    groups: Tuple[RuleGroup, ...]

    @staticmethod
    def inspect(
        path: str, source: str, mode: BuildMode = QueryMode.PROMQL, *,
        max_input_bytes: Optional[int] = None, max_tokens: Optional[int] = None,
        max_depth: Optional[int] = None, max_work: Optional[int] = None,
        max_output_bytes: Optional[int] = None, max_expanded_nodes: Optional[int] = None,
        experimental_functions: bool = False, features: Iterable[str] = (),
    ) -> RuleFile:
        """Check each decoded expression independently. Spans refer to its UTF-8 bytes."""
        from ._native_diagnostics import inspect_rules

        return inspect_rules(
            path, source, 0 if QueryMode(mode) == QueryMode.PROMQL else 1,
            max_input_bytes, max_tokens, max_depth, max_work, max_output_bytes,
            max_expanded_nodes, experimental_functions, features,
        )
