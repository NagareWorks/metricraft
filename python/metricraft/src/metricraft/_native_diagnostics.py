"""Optional ABI-4 exports. Each call returns one owned report, never AST handles."""
import ctypes
import json

from . import _native
from ._native_editing import BuildOptions
from ._native_parsing import Options, parse_options
from .builder.diagnostics import Diagnostic


def _bind(library):
    try:
        text, expr = library.mc_query_diagnose, library.mc_expr_diagnose
    except AttributeError as exc:
        raise RuntimeError("Query diagnostics require a matching MetriCraft native library") from exc
    text.argtypes = [ctypes.c_char_p, ctypes.c_size_t, ctypes.c_uint32, ctypes.POINTER(Options)]
    expr.argtypes = [_native.pointer, ctypes.c_uint32, ctypes.POINTER(BuildOptions)]
    text.restype = expr.restype = _native.pointer
    return text, expr


_text, _expr = _bind(_native.lib)


def _findings(items):
    return tuple(
        Diagnostic(item["code"], item["severity"], item["reason"],
                   tuple(item["path"]) if "path" in item else None,
                   tuple(item["span"]) if "span" in item else None)
        for item in items
    )


def _report(result):
    return _findings(json.loads(_native._string(result)))


def inspect_rules(path, source, mode, *limits):
    from .rules import RuleFile, RuleGroup, Rule

    if not isinstance(path, str) or not isinstance(source, str):
        raise TypeError("path and source must be strings")
    try:
        inspect = _native.lib.mc_rule_file_inspect
    except AttributeError as exc:
        raise RuntimeError("Rule inspection requires a matching MetriCraft native library") from exc
    inspect.argtypes = [ctypes.c_char_p, ctypes.c_size_t, ctypes.c_char_p, ctypes.c_size_t,
                        ctypes.c_uint32, ctypes.POINTER(Options)]
    inspect.restype = _native.pointer
    options = parse_options(*limits)
    label, data = path.encode("utf-8"), source.encode("utf-8")
    result = inspect(label, len(label), data, len(data), mode, ctypes.byref(options))
    report = json.loads(_native._string(result))
    return RuleFile(report["path"], tuple(
        RuleGroup(group["name"], tuple(
            Rule(rule["kind"], rule["name"], rule["expr"], _findings(rule["diagnostics"]))
            for rule in group["rules"]
        )) for group in report["groups"]
    ))


def diagnose_query(source, mode, *limits):
    if not isinstance(source, str):
        raise TypeError("source must be a string")
    options = parse_options(*limits)
    data = source.encode("utf-8")
    return _report(_text(data, len(data), mode, ctypes.byref(options)))


def diagnose(handle, mode, max_output_bytes, max_expanded_nodes, experimental_functions, features):
    if not isinstance(experimental_functions, bool):
        raise TypeError("experimental_functions must be a bool")
    options = BuildOptions(
        _native._budget(max_output_bytes, "max_output_bytes"),
        _native._budget(max_expanded_nodes, "max_expanded_nodes"),
        _native._feature_flags(experimental_functions, features),
    )
    return _report(_expr(handle, mode, ctypes.byref(options)))
