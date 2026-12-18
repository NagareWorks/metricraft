"""Traversal and occurrence edits of the immutable native expression graph."""
from __future__ import annotations

from typing import Callable, Iterable, Iterator, Literal, Optional, Tuple, TYPE_CHECKING

from ._types import BuildMode
from .capabilities import QueryMode
from .parsing import Validation, _source_mode

if TYPE_CHECKING:
    from ..ast import Fields, Occurrence
    from .query_builder import QueryBuilder

ValueType = Literal["scalar", "string", "instant", "range", "tuple"]


class EditingMixin:
    __slots__ = ()

    def _editing_handle(self):
        if self._handle is None:
            raise ValueError("start with parse() or a from_* factory before AST editing")
        return self._handle

    def node_kind(self) -> str:
        """Native node category, e.g. selector, function, aggregate, binary or number."""
        from .. import _native_editing
        return _native_editing.node_info(self._editing_handle(), 0)

    def fields(
        self, *, max_output_bytes: Optional[int] = None, max_items: Optional[int] = None,
    ) -> Fields:
        """Read one immutable metricraft.ast record without visiting expression children.

        Structural nodes without local metadata return None. Defaults allow 1 MiB
        of JSON and 10,000 items including the node and repeated metadata entries.
        """
        from .. import _native
        from ..ast import _decode
        try:
            payload = _native.inspect(
                self._editing_handle(), 3, 0, max_output_bytes, max_items, False,
            )
        except ValueError as exc:
            if str(exc) != "invalid diagnostic kind":
                raise
            raise RuntimeError(
                "Native library does not support AST fields. Install a matching "
                "MetriCraft wheel or rebuild the Rust workspace."
            ) from exc
        return _decode(payload)

    def value_type(self) -> ValueType:
        """Native value category: scalar, string, instant, range or tuple."""
        from .. import _native_editing
        return _native_editing.node_info(self._editing_handle(), 1)

    def children(self) -> Tuple[QueryBuilder, ...]:
        """Ordered owning handles sharing direct children; selectors/literals are leaves.

        Labels and literal durations are metadata, not children. WITH children are
        binding values in declaration order followed by the body. No subtree copy.
        """
        from .. import _native_editing
        return _native_editing.children(self._editing_handle(), self._from_handle)

    def at_path(self, path: Iterable[int]) -> QueryBuilder:
        """Select by zero-based child indexes; empty path shares this root.

        Paths contain at most 1024 unsigned size_t integers. Negative indexes,
        booleans, non-integers and missing children are rejected.
        """
        from .. import _native_editing
        return self._from_handle(_native_editing.at_path(self._editing_handle(), path))

    def shares_node(self, other: QueryBuilder) -> bool:
        """Test native node identity, not semantic equality or Python object identity."""
        from .query_builder import QueryBuilder
        if not isinstance(other, QueryBuilder):
            raise TypeError("other must be a QueryBuilder expression")
        from .. import _native_editing
        return _native_editing.shares_node(self._editing_handle(), other._editing_handle())

    def replace_at(
        self, path: Iterable[int], replacement: QueryBuilder,
        mode: BuildMode = QueryMode.METRICSQL, *,
        max_output_bytes: Optional[int] = None, max_expanded_nodes: Optional[int] = None,
        experimental_functions: bool = False, features: Iterable[str] = (),
        validation: Validation = "strict",
    ) -> QueryBuilder:
        """Replace one occurrence and validate the new root; neither input is mutated.

        Rebuild only ancestors and share unaffected nodes. A non-root replacement
        must preserve value_type(); an empty path replaces the whole root. Same-node
        replacement keeps native root identity but still validates dialect, flags,
        scopes and build budgets. Defaults match build(), including MetricsQL mode.
        Use validation="source" for an intermediate MetricsQL edit as in parse().
        """
        from .query_builder import QueryBuilder
        if not isinstance(replacement, QueryBuilder):
            raise TypeError("replacement must be a QueryBuilder expression")
        from .. import _native_editing
        selected = QueryMode(mode)
        handle = _native_editing.replace_at(
            self._editing_handle(), path, replacement._editing_handle(),
            0 if selected == QueryMode.PROMQL else 1, max_output_bytes,
            max_expanded_nodes, experimental_functions, features,
            _source_mode(selected, validation),
        )
        return self._from_handle(handle)

    def find(
        self, predicate: Callable[[Occurrence], bool], *, within: Iterable[int] = (),
        max_work: Optional[int] = None,
    ) -> Iterator[Occurrence]:
        """Yield matching occurrences in preorder with absolute paths and lexical scope.

        Limit the search to a subtree with within. The default traversal budget
        covers scheduled nodes, visited path indexes and declaration characters.
        """
        from .. import _traversal
        self._editing_handle()
        return _traversal.find(self, predicate, within, max_work)

    def rewrite(
        self, transform: Callable[[Occurrence], Optional[QueryBuilder]],
        mode: BuildMode = QueryMode.METRICSQL, *,
        within: Iterable[int] = (), all_matches: bool = False,
        max_work: Optional[int] = None, max_output_bytes: Optional[int] = None,
        max_expanded_nodes: Optional[int] = None, experimental_functions: bool = False,
        features: Iterable[str] = (), validation: Validation = "strict",
    ) -> QueryBuilder:
        """Replace the first match, or every outermost match when all_matches=True.

        Return None from transform to continue into children, or a QueryBuilder
        to replace this occurrence and skip its descendants. Edits refer to the
        original tree. The final root is validated even when nothing matches.
        WITH references must be explicit, including in value-only scopes.
        """
        from .. import _native_batch
        self._editing_handle()
        selected = QueryMode(mode)
        handle = _native_batch.rewrite(
            self, transform, within, max_work, all_matches,
            0 if selected == QueryMode.PROMQL else 1, _source_mode(selected, validation),
            max_output_bytes, max_expanded_nodes, experimental_functions, features,
        )
        return self._from_handle(handle)
