"""Read-only rule snapshots. The caller supplies YAML, never a file handle."""
from __future__ import annotations

from typing import Iterable, Literal, NamedTuple, Optional, Tuple

from .builder import Diagnostic, QueryBuilder, QueryMode
from .builder._types import BuildMode


class Rule(NamedTuple):
    kind: Literal["alert", "record"]
    name: str
    expr: str
    diagnostics: Tuple[Diagnostic, ...]


class RuleGroup(NamedTuple):
    name: str
    rules: Tuple[Rule, ...]


class RuleEdit(NamedTuple):
    group: int
    rule: int
    replacement: QueryBuilder


class RuleChange(NamedTuple):
    group: int
    rule: int
    kind: Literal["alert", "record"]
    name: str
    before: str
    after: str


class RulePreview(NamedTuple):
    source: str
    changes: Tuple[RuleChange, ...]


class RuleFile(NamedTuple):
    path: str
    groups: Tuple[RuleGroup, ...]

    @staticmethod
    def preview(
        path: str, source: str, edits: Iterable[RuleEdit], mode: BuildMode = QueryMode.PROMQL, *,
        max_input_bytes: Optional[int] = None, max_tokens: Optional[int] = None,
        max_depth: Optional[int] = None, max_work: Optional[int] = None,
        max_output_bytes: Optional[int] = None, max_expanded_nodes: Optional[int] = None,
        experimental_functions: bool = False, features: Iterable[str] = (),
    ) -> RulePreview:
        """Preview a batch against the original zero-based group and rule positions."""
        from ._native_rules import preview_rules

        return preview_rules(
            path, source, edits, 0 if QueryMode(mode) == QueryMode.PROMQL else 1,
            max_input_bytes, max_tokens, max_depth, max_work, max_output_bytes,
            max_expanded_nodes, experimental_functions, features,
        )

    @staticmethod
    def inspect(
        path: str, source: str, mode: BuildMode = QueryMode.PROMQL, *,
        max_input_bytes: Optional[int] = None, max_tokens: Optional[int] = None,
        max_depth: Optional[int] = None, max_work: Optional[int] = None,
        max_output_bytes: Optional[int] = None, max_expanded_nodes: Optional[int] = None,
        experimental_functions: bool = False, features: Iterable[str] = (),
    ) -> RuleFile:
        """Check each decoded expression independently. Spans refer to its UTF-8 bytes."""
        from ._native_rules import inspect_rules

        return inspect_rules(
            path, source, 0 if QueryMode(mode) == QueryMode.PROMQL else 1,
            max_input_bytes, max_tokens, max_depth, max_work, max_output_bytes,
            max_expanded_nodes, experimental_functions, features,
        )
