#ifndef METRICRAFT_H
#define METRICRAFT_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif

/* ABI 4. Every McExpr* returned by this library owns one immutable shared root.
 * Borrowed arguments must stay live during each call. Free each owner once. */
typedef struct McExpr McExpr;
typedef struct McError { uint32_t code; char *message; } McError;
uint32_t mc_abi_version(void);
McError *mc_last_error(void);
void mc_error_free(McError *error);
void mc_string_free(char *text);
void mc_expr_free(McExpr *expr);
McExpr *mc_expr_new(const char *op, const char *a, const char *b,
                    const McExpr *const *children, size_t count);
char *mc_expr_build(const McExpr *expr, uint32_t mode);
char *mc_expr_build_with_limits(const McExpr *expr, uint32_t mode,
                                size_t max_output_bytes, size_t max_expanded_nodes);
char *mc_expr_build_with_options(const McExpr *expr, uint32_t mode,
                                 size_t max_output_bytes, size_t max_expanded_nodes,
                                 uint32_t flags);
/* kind 0 = shared graph, 1 = analysis, 2 = rendered spans, 3 = local fields.
 * Kind 3 emits schema 1 JSON without visiting children. max_items counts the
 * node plus matcher, label, binding and parameter entries. Free with mc_string_free. */
char *mc_expr_inspect(const McExpr *expr, uint32_t kind, uint32_t mode,
                      size_t max_output_bytes, size_t max_items, uint32_t flags);

/* Optional additive parsing symbol; older ABI-4 binaries may not export it.
 * These structures have a fixed layout. Zero option fields select defaults.
 * Mode: 0 PromQL; 1 MetricsQL (supported subset).
 * Flags: bit 0 experimental functions, 1 legacy duration opt-in (no-op),
 *        2 legacy extended-range opt-in (now stable), 3 binary fill modifiers,
 *        4 legacy unquoted UTF-8 names opt-in (now accepted by default). */
typedef struct McParseOptions {
    size_t max_input_bytes, max_tokens, max_depth, max_work;
    size_t max_output_bytes, max_expanded_nodes;
    uint32_t flags;
} McParseOptions;
typedef struct McParseErrorInfo {
    /* 0 no parser error; 1 syntax; 2 validation; 3 dialect;
     * 4 unsupported; 5 limit; 6 other. Byte range is end-exclusive. */
    uint32_t kind;
    size_t start, end;
} McParseErrorInfo;
/* source is borrowed for this call; null is allowed only when source_len == 0.
 * options and error_info may be null. Output must not alias input. Error info
 * is caller-owned and zeroed on entry; message uses mc_last_error as above.
 * Returns null on failure, otherwise an owner freed with mc_expr_free. */
McExpr *mc_expr_parse(const uint8_t *source, size_t source_len, uint32_t mode,
                      const McParseOptions *options, McParseErrorInfo *error_info);

/* Optional additive editing exports. No operation mutates an input expression.
 * Returned owners survive freeing their inputs; unaffected subtrees are shared. */
typedef struct McBuildOptions {
    size_t max_output_bytes, max_expanded_nodes;
    uint32_t flags;
} McBuildOptions;

/* Optional ABI-4 diagnostics. Inputs follow mc_expr_parse and build options.
 * Returns a JSON array of {code, severity, reason, path | span}. An empty
 * path denotes the root. A span is [start, end) in UTF-8 bytes. Query errors
 * are findings. NULL indicates an ABI error. Free text with mc_string_free. */
char *mc_query_diagnose(const uint8_t *source, size_t source_len, uint32_t mode,
                        const McParseOptions *options);
char *mc_expr_diagnose(const McExpr *expr, uint32_t mode, const McBuildOptions *options);

/* Inspect one rule document. Both counted buffers follow the source contract above.
 * Returns owned JSON (mc_string_free) or null for malformed YAML or ABI errors. */
char *mc_rule_file_inspect(const uint8_t *path, size_t path_len,
                           const uint8_t *source, size_t source_len, uint32_t mode,
                           const McParseOptions *options);

/* Preview an atomic batch against original zero-based positions. Borrow all
 * expressions for the call. An empty batch may use NULL. Up to 100000 edits.
 * Free the owned {source, changes} JSON with mc_string_free. NULL on error. */
typedef struct McRuleEdit {
    size_t group, rule;
    const McExpr *replacement;
} McRuleEdit;
char *mc_rule_file_preview(const uint8_t *path, size_t path_len,
                           const uint8_t *source, size_t source_len, uint32_t mode,
                           const McParseOptions *options, const McRuleEdit *edits, size_t count);

/* Optional ABI-4 builder and bounded occurrence search. A step's byte slices
 * are UTF-8. Edges index earlier steps. Data and edges are each concatenated
 * in step order. All arrays are borrowed and may be null only when empty.
 * The last step is the root. A successful compile validates the root and
 * returns an owner. If text is non-null, it receives an owned string on
 * success or null on failure. It must be writable and must not alias inputs.
 * Limits are 100,000 steps and 4 MiB of operands and child indexes. */
typedef struct McStep {
    size_t op_len, a_len, b_len, children;
} McStep;
McExpr *mc_expr_compile(const McStep *steps, size_t count,
                        const uint8_t *data, size_t data_len,
                        const size_t *edges, size_t edge_count,
                        uint32_t mode, const McBuildOptions *options, char **text);
/* Each non-null C string is an exact filter. Scope is a path from the root.
 * Search 0 = all paths, 1 = first, 2 = outermost (non-overlapping).
 * Zero work and match limits select the native parse and build defaults.
 * Returns a JSON array of absolute paths in preorder. Free with mc_string_free. */
char *mc_expr_find(const McExpr *expr, const char *kind, const char *value_type,
                   const char *name, const size_t *within, size_t depth,
                   uint32_t search, size_t max_work, size_t max_matches);
/* kind 0 = node kind, 1 = value type, 2 = template role (none, with,
 * parameters, typed_parameters, call, value, unbound), 3 = JSON-quoted
 * reference name (references only). Free output with mc_string_free. */
char *mc_expr_node_info(const McExpr *expr, uint32_t kind);
/* Query count with (output=NULL, capacity=0); otherwise fill caller-owned slots.
 * Returns count or -1. Free each returned owner with mc_expr_free. Capacity errors
 * leave output untouched. The caller owns the output array, not the library.
 * Inputs must stay live, and output must not alias them. Leaves have zero children. */
ptrdiff_t mc_expr_children(const McExpr *expr, McExpr **output, size_t capacity);
/* Paths contain at most 1024 zero-based child indexes; empty path selects root.
 * Nonempty paths require len readable size_t values. Returned handles are owners. */
McExpr *mc_expr_at_path(const McExpr *expr, const size_t *indexes, size_t len);
/* Returns 1 if native node identity matches, 0 otherwise, -1 on error. */
int32_t mc_expr_shares_node(const McExpr *expr, const McExpr *other);
/* Null options or zero budgets use build defaults; flags are described above.
 * Mode is explicit: 0 PromQL, 1 MetricsQL. No-op edits still validate the root.
 * Non-root replacements must preserve value type. Null result reports failure. */
McExpr *mc_expr_replace_at(const McExpr *expr, const size_t *indexes, size_t len,
                         const McExpr *replacement, uint32_t mode,
                         const McBuildOptions *options);

/* Optional ABI-4 batch edit. Borrowed root, paths and replacements must stay
 * live through the call. Paths refer to original occurrences in lexicographic
 * order, with no duplicate or overlapping paths. count must fit the expanded
 * node budget. A null array is legal only with zero count (validate unchanged).
 * Validation 0 = strict, 1 = MetricsQL source only. Free result with mc_expr_free. */
typedef struct McReplacement {
    const size_t *indexes;
    size_t len;
    const McExpr *replacement;
} McReplacement;
McExpr *mc_expr_replace_many(const McExpr *expr, const McReplacement *edits,
                           size_t count, uint32_t mode, uint32_t validation,
                           const McBuildOptions *options);

/* Optional MetricsQL source operations. Same pointer, budget, error and
 * ownership contracts as parse, replace_at and build. These preserve source
 * structure for editing. Use a strict build before execution. */
McExpr *mc_expr_parse_metricsql_source(const uint8_t *source, size_t source_len,
                                       const McParseOptions *options, McParseErrorInfo *error_info);
McExpr *mc_expr_replace_metricsql_source_at(const McExpr *expr, const size_t *indexes, size_t len,
                                            const McExpr *replacement, const McBuildOptions *options);
char *mc_expr_render_metricsql_source(const McExpr *expr, const McBuildOptions *options);
/* Expand explicit WITH definitions. The result has a new owner. Free it with
 * mc_expr_free. Zero max_work uses the parser default. */
McExpr *mc_expr_resolve_metricsql(const McExpr *expr, const McBuildOptions *options, size_t max_work);

#ifdef __cplusplus
}
#endif
#endif
