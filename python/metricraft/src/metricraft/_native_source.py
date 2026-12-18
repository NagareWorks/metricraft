"""Lazy ABI-4 extensions for editable MetricsQL source."""
import ctypes

from . import _native
from ._native_editing import BuildOptions
from ._native_parsing import ErrorInfo, Options


def _bind(library):
    owner, size, ptr = _native.pointer, ctypes.c_size_t, ctypes.POINTER
    try:
        parse = library.mc_expr_parse_metricsql_source
        replace_at = library.mc_expr_replace_metricsql_source_at
        render = library.mc_expr_render_metricsql_source
    except AttributeError as exc:
        raise RuntimeError(
            "Native library does not support editable MetricsQL source. "
            "Install a matching MetriCraft wheel or rebuild the Rust workspace."
        ) from exc
    parse.argtypes = [ctypes.c_char_p, size, ptr(Options), ptr(ErrorInfo)]
    replace_at.argtypes = [owner, ptr(size), size, owner, ptr(BuildOptions)]
    render.argtypes = [owner, ptr(BuildOptions)]
    parse.restype = replace_at.restype = render.restype = owner
    return parse, replace_at, render


parse, replace_at, _render = _bind(_native.lib)


def render(handle, max_output_bytes, max_expanded_nodes):
    options = BuildOptions(
        _native._budget(max_output_bytes, "max_output_bytes"),
        _native._budget(max_expanded_nodes, "max_expanded_nodes"),
        0,
    )
    return _native._string(_render(handle, ctypes.byref(options)))
