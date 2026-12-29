//go:build cgo && amd64 && (linux || windows)

package metricraft

/*
#cgo CFLAGS: -I${SRCDIR}/../crates/metricraft-ffi/include
#cgo linux LDFLAGS: -l:libmetricraft_ffi.a -lutil -lrt -lpthread -lm -ldl
#cgo windows LDFLAGS: -l:libmetricraft_ffi.a -lkernel32 -lntdll -luserenv -lws2_32 -ldbghelp -lsynchronization
#include "bridge.h"
*/
import "C"

import (
	"encoding/json"
	"errors"
	"fmt"
	"runtime"
	"sync"
	"unsafe"

	// Retain the shared C declarations when applications run go mod vendor.
	_ "github.com/NagareWorks/metricraft/crates/metricraft-ffi/include"
)

// Static linkage also checks the required optional ABI-4 exports at link time.
var checkABI = sync.OnceValue(func() error {
	if v := C.mc_abi_version(); v != 4 {
		return fmt.Errorf("metricraft: linked ABI %d, want 4", v)
	}
	return nil
})

func nativeError(err *C.McError) error {
	if err == nil {
		return errors.New("metricraft: native operation failed without a diagnostic")
	}
	defer C.mc_error_free(err)
	return errors.New(C.GoString(err.message))
}

func (o Options) buildOptions() C.McBuildOptions {
	b := C.McBuildOptions{max_output_bytes: C.size_t(o.MaxOutputBytes), max_expanded_nodes: C.size_t(o.MaxExpandedNodes)}
	if o.ExperimentalFunctions {
		b.flags |= 1
	}
	if o.BinaryFillModifiers {
		b.flags |= 8
	}
	return b
}

// The mutex protects only lifetime transitions. Never hold it while entering
// Rust or acquiring another owner, even if several inputs are the same root.
type owner struct {
	mu       sync.Mutex
	ptr      *C.McExpr
	rendered string
	readers  int
	closed   bool
}

func (o Options) own(ptr *C.McExpr, err *C.McError) (*Query, error) {
	return o.ownRendered(ptr, err, "")
}

func (o Options) ownRendered(ptr *C.McExpr, err *C.McError, rendered string) (*Query, error) {
	if ptr == nil {
		return nil, nativeError(err)
	}
	h := &owner{ptr: ptr, rendered: rendered}
	runtime.SetFinalizer(h, (*owner).close)
	return &Query{owner: h, opts: o}, nil
}

func (q *Query) borrow() *C.McExpr {
	if q == nil || q.owner == nil {
		return nil
	}
	h := q.owner
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.closed {
		return nil
	}
	h.readers++
	return h.ptr
}

func (h *owner) release() {
	h.mu.Lock()
	h.readers--
	h.unlock()
}

func (h *owner) close() {
	h.mu.Lock()
	h.closed = true
	h.unlock()
}

func (h *owner) unlock() {
	var free *C.McExpr
	if h.closed && h.readers == 0 {
		free, h.ptr = h.ptr, nil
		h.rendered = ""
	}
	h.mu.Unlock()
	if free != nil {
		C.mc_expr_free(free)
	}
}

// Close is idempotent. New operations fail with ErrClosed. Calls that already
// borrowed the native root finish normally and the last one frees it.
func (q *Query) Close() error {
	if q != nil && q.owner != nil {
		q.owner.close()
	}
	return nil
}

func (o Options) parseOptions() C.McParseOptions {
	b := o.buildOptions()
	return C.McParseOptions{
		max_input_bytes: C.size_t(o.MaxInputBytes), max_tokens: C.size_t(o.MaxTokens),
		max_depth: C.size_t(o.MaxDepth), max_work: C.size_t(o.MaxWork),
		max_output_bytes: b.max_output_bytes, max_expanded_nodes: b.max_expanded_nodes, flags: b.flags,
	}
}

// Parse reads a counted UTF-8 string. Embedded NUL bytes are not terminators.
func (o Options) Parse(text string) (*Query, error) {
	if err := o.validate(); err != nil {
		return nil, err
	}
	options := o.parseOptions()
	var info C.McParseErrorInfo
	var err *C.McError
	ptr := C.go_parse((*C.uint8_t)(unsafe.Pointer(unsafe.StringData(text))), C.size_t(len(text)),
		C.uint32_t(o.Dialect), options, &info, &err)
	if ptr == nil && info.kind != 0 {
		return nil, &ParseError{Kind: ErrorKind(info.kind), Start: int(info.start), End: int(info.end), Message: nativeError(err).Error()}
	}
	return o.own(ptr, err)
}

// InspectRules uses the configured dialect, features and per-expression limits.
// Malformed rule YAML returns an error. Query issues stay on the affected rule.
func (o Options) InspectRules(filename, source string) (RuleFile, error) {
	if err := o.validate(); err != nil {
		return RuleFile{}, err
	}
	var err *C.McError
	text := C.go_inspect_rules((*C.uint8_t)(unsafe.Pointer(unsafe.StringData(filename))), C.size_t(len(filename)),
		(*C.uint8_t)(unsafe.Pointer(unsafe.StringData(source))), C.size_t(len(source)),
		C.uint32_t(o.Dialect), o.parseOptions(), &err)
	if text == nil {
		return RuleFile{}, nativeError(err)
	}
	defer C.mc_string_free(text)
	var file RuleFile
	if err := json.Unmarshal([]byte(C.GoString(text)), &file); err != nil {
		return RuleFile{}, err
	}
	return file, nil
}

func decodeReport(text *C.char, err *C.McError) ([]Diagnostic, error) {
	if text == nil {
		return nil, nativeError(err)
	}
	defer C.mc_string_free(text)
	var out []Diagnostic
	if err := json.Unmarshal([]byte(C.GoString(text)), &out); err != nil {
		return nil, err
	}
	return out, nil
}

// Diagnose returns query failures as findings. Invalid SDK inputs return an error.
func (o Options) Diagnose(text string) ([]Diagnostic, error) {
	if err := o.validate(); err != nil {
		return nil, err
	}
	var err *C.McError
	report := C.go_query_diagnose((*C.uint8_t)(unsafe.Pointer(unsafe.StringData(text))),
		C.size_t(len(text)), C.uint32_t(o.Dialect), o.parseOptions(), &err)
	return decodeReport(report, err)
}

// Diagnose checks this expression in its original dialect without reparsing.
func (q *Query) Diagnose() ([]Diagnostic, error) {
	root := q.borrow()
	if root == nil {
		return nil, ErrClosed
	}
	defer q.owner.release()
	var err *C.McError
	report := C.go_expr_diagnose(root, C.uint32_t(q.opts.Dialect), q.opts.buildOptions(), &err)
	return decodeReport(report, err)
}

// Build validates the root and returns a canonical query in its original dialect.
func (q *Query) Build() (string, error) {
	root := q.borrow()
	if root == nil {
		return "", ErrClosed
	}
	defer q.owner.release()
	if s := q.owner.rendered; s != "" {
		return s, nil
	}
	var err *C.McError
	text := C.go_build(root, C.uint32_t(q.opts.Dialect), q.opts.buildOptions(), &err)
	if text == nil {
		return "", nativeError(err)
	}
	defer C.mc_string_free(text)
	return C.GoString(text), nil
}

func indexes(path Path) *C.size_t {
	return (*C.size_t)(unsafe.Pointer(unsafe.SliceData(path)))
}

type planStep = C.McStep

func makeStep(n *instruction) planStep {
	return planStep{op_len: C.size_t(len(n.op)), a_len: C.size_t(len(n.a)), b_len: C.size_t(len(n.b)), children: C.size_t(len(n.children))}
}

// Build renders a new graph with the dialect's defaults and releases its handle.
func (q Builder) Build(dialect Dialect) (string, error) {
	_, text, err := (Options{Dialect: dialect}).compile(q, false)
	return text, err
}

// Compile checks the completed expression and caches its first rendering.
func (o Options) Compile(builder Builder) (*Query, error) {
	root, text, err := o.compile(builder, true)
	if err != nil {
		return nil, err
	}
	return o.ownRendered(root, nil, text)
}

func (o Options) compile(builder Builder, keep bool) (*C.McExpr, string, error) {
	if err := o.validate(); err != nil {
		return nil, "", err
	}
	p, err := builder.plan()
	if err != nil {
		return nil, "", err
	}
	var message *C.McError
	var text *C.char
	root := C.go_compile(unsafe.SliceData(p.steps), C.size_t(len(p.steps)),
		(*C.uint8_t)(unsafe.Pointer(unsafe.SliceData(p.data))), C.size_t(len(p.data)),
		(*C.size_t)(unsafe.Pointer(unsafe.SliceData(p.edges))), C.size_t(len(p.edges)),
		C.uint32_t(o.Dialect), o.buildOptions(), C.bool(keep), &text, &message)
	if text == nil {
		return nil, "", nativeError(message)
	}
	defer C.mc_string_free(text)
	return root, C.GoString(text), nil
}

// At returns a new owner of the node at path.
func (q *Query) At(path Path) (*Query, error) {
	root := q.borrow()
	if root == nil {
		return nil, ErrClosed
	}
	defer q.owner.release()
	var err *C.McError
	ptr := C.go_at(root, indexes(path), C.size_t(len(path)), &err)
	return q.opts.own(ptr, err)
}

// SharesNode reports whether the roots point to the same native node.
func (q *Query) SharesNode(other *Query) (bool, error) {
	a := q.borrow()
	if a == nil {
		return false, ErrClosed
	}
	defer q.owner.release()
	b := other.borrow()
	if b == nil {
		return false, ErrClosed
	}
	defer other.owner.release()
	var err *C.McError
	result := C.go_shares(a, b, &err)
	if result < 0 {
		return false, nativeError(err)
	}
	return result == 1, nil
}

// ReplaceAt returns a new validated root, sharing all unaffected branches.
// The receiver's dialect, feature flags and limits govern validation.
func (q *Query) ReplaceAt(path Path, value *Query) (*Query, error) {
	root := q.borrow()
	if root == nil {
		return nil, ErrClosed
	}
	defer q.owner.release()
	replacement := value.borrow()
	if replacement == nil {
		return nil, ErrClosed
	}
	defer value.owner.release()
	var err *C.McError
	ptr := C.go_replace(root, indexes(path), C.size_t(len(path)), replacement,
		C.uint32_t(q.opts.Dialect), q.opts.buildOptions(), &err)
	return q.opts.own(ptr, err)
}
