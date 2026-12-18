"""Optional borrowed batch inputs for immutable native AST rewrites."""
import ctypes

from . import _native
from ._native_editing import BuildOptions, _path, _result
from ._traversal import replacements


class _Replacement(ctypes.Structure):
    _fields_ = [("indexes", ctypes.POINTER(ctypes.c_size_t)), ("length", ctypes.c_size_t),
                ("replacement", _native.pointer)]


def _bind(library):
    try:
        replace = library.mc_expr_replace_many
    except AttributeError as exc:
        raise RuntimeError(
            "Native library does not support AST rewrites. Install a matching "
            "MetriCraft wheel or rebuild the Rust workspace."
        ) from exc
    replace.argtypes = [_native.pointer, ctypes.POINTER(_Replacement), ctypes.c_size_t,
                        ctypes.c_uint32, ctypes.c_uint32, ctypes.POINTER(BuildOptions)]
    replace.restype = _native.pointer
    return replace


_replace = _bind(_native.lib)


def rewrite(root, transform, within, max_work, all_matches, mode, source_mode,
            max_output_bytes, max_expanded_nodes, experimental_functions, features):
    if not isinstance(experimental_functions, bool):
        raise TypeError("experimental_functions must be a bool")
    options = BuildOptions(
        _native._budget(max_output_bytes, "max_output_bytes"),
        _native._budget(max_expanded_nodes, "max_expanded_nodes"),
        _native._feature_flags(experimental_functions, features),
    )
    # Retain the Python owners as well as the index buffers throughout the call.
    edits = replacements(root, transform, within, max_work, all_matches)
    array = (_Replacement * len(edits))()
    for i, (path, expression) in enumerate(edits):
        array[i] = _Replacement(_path(path), len(path), expression._editing_handle())
    result = _replace(root._editing_handle(), array, len(edits), mode, source_mode, ctypes.byref(options))
    return _result(result, not result)
