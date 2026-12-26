#ifndef METRICRAFT_GO_H
#define METRICRAFT_GO_H

#include "metricraft.h"

// mc_last_error reads thread-local state. A goroutine can move to a different
// thread between cgo calls, so take the owned error before returning to Go.
static inline McExpr *go_parse(const uint8_t *src, size_t count, uint32_t mode,
                               McParseOptions opts, McParseErrorInfo *info, McError **err) {
    McExpr *p = mc_expr_parse(src, count, mode, &opts, info);
    if (!p) *err = mc_last_error();
    return p;
}

static inline char *go_build(const McExpr *expr, uint32_t mode, McBuildOptions opts,
                             McError **err) {
    char *p = mc_expr_build_with_options(expr, mode, opts.max_output_bytes,
                                         opts.max_expanded_nodes, opts.flags);
    if (!p) *err = mc_last_error();
    return p;
}

static inline McExpr *go_at(const McExpr *expr, const size_t *path, size_t n, McError **err) {
    McExpr *p = mc_expr_at_path(expr, path, n);
    if (!p) *err = mc_last_error();
    return p;
}

static inline int32_t go_shares(const McExpr *a, const McExpr *b, McError **err) {
    int32_t result = mc_expr_shares_node(a, b);
    if (result < 0) *err = mc_last_error();
    return result;
}

static inline McExpr *go_replace(const McExpr *expr, const size_t *path, size_t n,
                                 const McExpr *replacement, uint32_t mode,
                                 McBuildOptions opts, McError **err) {
    McExpr *p = mc_expr_replace_at(expr, path, n, replacement, mode, &opts);
    if (!p) *err = mc_last_error();
    return p;
}
#endif
