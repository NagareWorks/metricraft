#ifndef METRICRAFT_GO_H
#define METRICRAFT_GO_H

#include "metricraft.h"
#include <stdbool.h>

// mc_last_error reads thread-local state. A goroutine can move to a different
// thread between cgo calls, so take the owned error before returning to Go.
static inline McExpr *go_parse(const uint8_t *src, size_t count, uint32_t mode,
                               McParseOptions opts, McParseErrorInfo *info, McError **err) {
    McExpr *p = mc_expr_parse(src, count, mode, &opts, info);
    if (!p) *err = mc_last_error();
    return p;
}

static inline char *go_preview_rules(const uint8_t *path, size_t path_len,
                                     const uint8_t *src, size_t n, uint32_t mode,
                                     McParseOptions opts, const McRuleEdit *edits,
                                     size_t count, McError **err) {
    char *p = mc_rule_file_preview(path, path_len, src, n, mode, &opts, edits, count);
    if (!p) *err = mc_last_error();
    return p;
}

static inline char *go_inspect_rules(const uint8_t *path, size_t path_len,
                                     const uint8_t *src, size_t n, uint32_t mode,
                                     McParseOptions opts, McError **err) {
    char *p = mc_rule_file_inspect(path, path_len, src, n, mode, &opts);
    if (!p) *err = mc_last_error();
    return p;
}

static inline char *go_query_diagnose(const uint8_t *src, size_t n, uint32_t mode,
                                      McParseOptions opts, McError **err) {
    char *p = mc_query_diagnose(src, n, mode, &opts);
    if (!p) *err = mc_last_error();
    return p;
}

static inline char *go_expr_diagnose(const McExpr *expr, uint32_t mode,
                                     McBuildOptions opts, McError **err) {
    char *p = mc_expr_diagnose(expr, mode, &opts);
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

static inline McExpr *go_compile(const McStep *steps, size_t count,
                                 const uint8_t *data, size_t data_len,
                                 const size_t *edges, size_t edge_count,
                                 uint32_t mode, McBuildOptions opts,
                                 bool keep, char **text, McError **err) {
    McExpr *p = mc_expr_compile(steps, count, data, data_len, edges, edge_count,
                                mode, &opts, text);
    if (!p) *err = mc_last_error();
    if (p && !keep) {
        mc_expr_free(p);
        return NULL;
    }
    return p;
}

static inline McExpr *go_batch(const McExpr *expr, const McReplacement *edits, size_t count,
                               uint32_t mode, McBuildOptions opts, McError **err) {
    McExpr *p = mc_expr_replace_many(expr, edits, count, mode, 0, &opts);
    if (!p) *err = mc_last_error();
    return p;
}

static inline char *go_find(const McExpr *expr, const char *kind, const char *value_type,
                           const char *name, const size_t *within, size_t depth,
                           uint32_t search, size_t work, size_t limit, McError **err) {
    char *p = mc_expr_find(expr, kind, value_type, name, within, depth, search, work, limit);
    if (!p) *err = mc_last_error();
    return p;
}

static inline McExpr *go_resolve(const McExpr *expr, McBuildOptions opts,
                                 size_t work, McError **err) {
    McExpr *p = mc_expr_resolve_metricsql(expr, &opts, work);
    if (!p) *err = mc_last_error();
    return p;
}
#endif
