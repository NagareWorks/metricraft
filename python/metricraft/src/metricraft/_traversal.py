"""Iterative traversal by occurrence, including MetricsQL lexical scopes."""
import ctypes
from types import MappingProxyType

from . import _native, _native_editing
from .ast import Occurrence, _Scope


def _declarations(node, reserve):
    role = _native_editing.template_role(node)
    if role not in ("with", "parameters", "typed_parameters"):
        return None, role
    remaining = reserve(0)
    # A JSON string needs at most six bytes per character plus quotes,
    # delimiters and a fixed envelope. Do not inherit debug dump limits.
    maximum = ctypes.c_size_t(-1).value
    try:
        fields = node.fields(max_items=min(maximum, remaining + 1),
                             max_output_bytes=min(maximum, 10 * remaining + 128))
    except ValueError as exc:
        if "node fields exceed" not in str(exc):
            raise
        raise ValueError("AST traversal exceeds max_work") from exc
    names = fields.bindings if role == "with" else fields.parameters
    reserve(sum(max(1, len(name)) for name in names))
    # One immutable index per scope, shared by all declaration prefixes.
    return MappingProxyType({name: i for i, name in enumerate(names)}), role


def _children(item, index, reserve):
    node, path, scope = item.node, item.path, item._scope
    if index is None:
        children = _native_editing.children(node._editing_handle(), node._from_handle, reserve)
        if not children:
            return
        pairs = enumerate(children)
    else:
        reserve(1)
        pairs = ((index, node.at_path((index,))),)
    if len(path) == 1024:
        raise ValueError("AST path exceeds 1024 steps")
    names, role = _declarations(node, reserve)
    for i, child in pairs:
        env = scope
        if names is not None:
            # Declaration i sees only [0, i). The body sees every declaration.
            env = _Scope(scope, path, names, i if role == "with" else len(names), role)
        yield Occurrence(child, path + (i,), node, env)


def _walk(root, within, max_work):
    """Send True to prune the occurrence just yielded, including its descendants."""
    remaining = _native._budget(max_work, "max_work") or 1_000_000

    def reserve(units):
        nonlocal remaining
        remaining -= units
        if remaining < 0:
            raise ValueError("AST traversal exceeds max_work")
        return remaining

    anchor = tuple(_native_editing._path(within))
    reserve(1)
    stack = [iter((Occurrence(root, (), None, None),))]
    while stack:
        item = next(stack[-1], None)
        if item is None:
            stack.pop()
            continue
        depth = len(item.path)
        reserve(depth)
        index = anchor[depth] if depth < len(anchor) else None
        if index is None and (yield item):
            continue
        stack.append(_children(item, index, reserve))


def find(root, predicate, within, max_work):
    if not callable(predicate):
        raise TypeError("predicate must be callable")
    for item in _walk(root, within, max_work):
        matched = predicate(item)
        if not isinstance(matched, bool):
            raise TypeError("predicate must return a bool")
        if matched:
            yield item


def replacements(root, transform, within, max_work, all_matches):
    from .builder.query_builder import QueryBuilder

    if not callable(transform):
        raise TypeError("transform must be callable")
    if not isinstance(all_matches, bool):
        raise TypeError("all_matches must be a bool")
    changes = []
    visits = _walk(root, within, max_work)
    prune = None
    while True:
        try:
            item = visits.send(prune)
        except StopIteration:
            return changes
        result = transform(item)
        prune = result is not None
        if prune:
            if not isinstance(result, QueryBuilder):
                raise TypeError("transform must return a QueryBuilder or None")
            result._editing_handle()
            changes.append((item.path, result))
            if not all_matches:
                return changes
