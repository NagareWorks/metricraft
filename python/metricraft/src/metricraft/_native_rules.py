"""Borrow live AST handles for one call. No file or AST owner escapes."""
import ctypes
from itertools import islice
import json

from . import _native
from ._native_diagnostics import _findings
from ._native_parsing import Options, parse_options
from .builder import QueryBuilder
from .rules import Rule, RuleChange, RuleEdit, RuleFile, RuleGroup, RulePreview


class _RuleEdit(ctypes.Structure):
    _fields_ = [("group", ctypes.c_size_t), ("rule", ctypes.c_size_t),
                ("replacement", _native.pointer)]


def _call(path, source, mode, limits, batch=None):
    if not isinstance(path, str) or not isinstance(source, str):
        raise TypeError("path and source must be strings")
    symbol = "mc_rule_file_inspect" if batch is None else "mc_rule_file_preview"
    try:
        function = getattr(_native.lib, symbol)
    except AttributeError as exc:
        raise RuntimeError("Rule operations require a matching MetriCraft native library") from exc
    args = [ctypes.c_char_p, ctypes.c_size_t, ctypes.c_char_p, ctypes.c_size_t,
            ctypes.c_uint32, ctypes.POINTER(Options)]
    if batch is not None:
        args.extend([ctypes.POINTER(_RuleEdit), ctypes.c_size_t])
    function.argtypes = args
    function.restype = _native.pointer
    options = parse_options(*limits)
    label, data = path.encode("utf-8"), source.encode("utf-8")
    extra = () if batch is None else (batch, len(batch))
    result = function(label, len(label), data, len(data), mode, ctypes.byref(options), *extra)
    return json.loads(_native._string(result))


def inspect_rules(path, source, mode, *limits):
    report = _call(path, source, mode, limits)
    return RuleFile(report["path"], tuple(
        RuleGroup(group["name"], tuple(
            Rule(rule["kind"], rule["name"], rule["expr"], _findings(rule["diagnostics"]))
            for rule in group["rules"]
        )) for group in report["groups"]
    ))


def preview_rules(path, source, edits, mode, *limits):
    items = tuple(islice(edits, 100_001))
    if len(items) > 100_000:
        raise ValueError("too many rule edits")
    batch = (_RuleEdit * len(items))()
    # A computed attribute may return a new owner on every access. Retain
    # exactly the objects whose borrowed pointers go into the native batch.
    owners = []
    for i, edit in enumerate(items):
        if not isinstance(edit, RuleEdit):
            raise TypeError("expected RuleEdit")
        group, rule, replacement = edit.group, edit.rule, edit.replacement
        if not isinstance(replacement, QueryBuilder):
            raise TypeError("expected a QueryBuilder replacement")
        for index in (group, rule):
            if isinstance(index, bool) or not isinstance(index, int):
                raise TypeError("rule indexes must be integers")
            if index < 0 or index > ctypes.c_size_t(-1).value:
                raise ValueError("rule index outside the native unsigned range")
        owners.append(replacement)
        batch[i] = _RuleEdit(group, rule, replacement._editing_handle())
    report = _call(path, source, mode, limits, batch)
    return RulePreview(report["source"], tuple(RuleChange(**item) for item in report["changes"]))
