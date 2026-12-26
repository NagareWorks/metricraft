//go:build cgo && amd64 && (linux || windows)

package metricraft

/*
#include "bridge.h"
*/
import "C"

import (
	"encoding/json"
	"errors"
	"runtime"
	"strings"
	"unsafe"
)

// Edit identifies a replacement by its original occurrence path.
type Edit struct {
	Path  Path
	Value *Query
}

// ReplaceMany validates a batch of sorted, disjoint paths and rebuilds affected
// ancestors once. All paths refer to the receiver before editing. On failure
// the receiver and every replacement are unchanged.
func (q *Query) ReplaceMany(edits []Edit) (*Query, error) {
	root := q.borrow()
	if root == nil {
		return nil, ErrClosed
	}
	defer q.owner.release()
	return q.batch(root, edits, nil)
}

func (q *Query) batch(root *C.McExpr, edits []Edit, shared *C.McExpr) (*Query, error) {
	limit := q.opts.MaxExpandedNodes
	if limit == 0 {
		limit = 100000
	}
	if uint(len(edits)) > limit {
		return nil, errors.New("metricraft: too many edits")
	}
	work := q.opts.MaxWork
	if work == 0 {
		work = 1000000
	}
	total := 0
	for _, edit := range edits {
		if len(edit.Path) > 1024 || uint(len(edit.Path)+1) > work {
			return nil, errors.New("metricraft: edit path budget exceeded")
		}
		work -= uint(len(edit.Path) + 1)
		total += len(edit.Path)
	}

	// One pinned backing array makes nested path pointers valid for cgo.
	// Nothing is retained by Rust when the call returns.
	paths := make(Path, 0, total)
	if total > 0 {
		var pin runtime.Pinner
		pin.Pin(unsafe.SliceData(paths))
		defer pin.Unpin()
	}
	batch := make([]C.McReplacement, len(edits))
	var retained []*owner
	if shared == nil {
		retained = make([]*owner, 0, len(edits))
	}
	defer func() {
		for _, h := range retained {
			h.release()
		}
	}()
	for i, edit := range edits {
		ptr := shared
		if ptr == nil {
			ptr = edit.Value.borrow()
			if ptr == nil {
				return nil, ErrClosed
			}
			retained = append(retained, edit.Value.owner)
		}
		offset := len(paths)
		paths = append(paths, edit.Path...)
		batch[i] = C.McReplacement{replacement: ptr, len: C.size_t(len(edit.Path))}
		if len(edit.Path) > 0 {
			batch[i].indexes = indexes(paths[offset:])
		}
	}
	var err *C.McError
	ptr := C.go_batch(root, unsafe.SliceData(batch), C.size_t(len(batch)),
		C.uint32_t(q.opts.Dialect), q.opts.buildOptions(), &err)
	return q.opts.own(ptr, err)
}

// Filter matches exact node attributes. Empty fields match any value.
// Within restricts traversal to a subtree. Results are absolute paths.
type Filter struct {
	Kind      string
	ValueType ValueType
	Name      string
	Within    Path
}

// Find returns every matching occurrence in preorder, including repeated
// occurrences of shared nodes. The result is bounded by MaxWork and MaxExpandedNodes.
func (q *Query) Find(f Filter) ([]Path, error) {
	root := q.borrow()
	if root == nil {
		return nil, ErrClosed
	}
	defer q.owner.release()
	return q.find(root, f, 0)
}

func (q *Query) find(root *C.McExpr, f Filter, mode C.uint32_t) ([]Path, error) {
	var args [3]*C.char
	for i, s := range [...]string{f.Kind, string(f.ValueType), f.Name} {
		if s == "" {
			continue
		}
		if strings.IndexByte(s, 0) >= 0 {
			return nil, errors.New("metricraft: NUL in search filter")
		}
		buf := append([]byte(s), 0)
		args[i] = (*C.char)(unsafe.Pointer(&buf[0]))
	}
	var err *C.McError
	text := C.go_find(root, args[0], args[1], args[2], indexes(f.Within), C.size_t(len(f.Within)),
		mode, C.size_t(q.opts.MaxWork), C.size_t(q.opts.MaxExpandedNodes), &err)
	if text == nil {
		return nil, nativeError(err)
	}
	defer C.mc_string_free(text)
	var paths []Path
	if err := json.Unmarshal([]byte(C.GoString(text)), &paths); err != nil {
		return nil, err
	}
	return paths, nil
}

// Rewrite replaces the first matching occurrence, or every outermost match
// when all is true. An empty match set returns an independent owner.
func (q *Query) Rewrite(f Filter, replacement *Query, all bool) (*Query, error) {
	root := q.borrow()
	if root == nil {
		return nil, ErrClosed
	}
	defer q.owner.release()
	value := replacement.borrow()
	if value == nil {
		return nil, ErrClosed
	}
	defer replacement.owner.release()
	mode := C.uint32_t(1)
	if all {
		mode = 2
	}
	paths, err := q.find(root, f, mode)
	if err != nil {
		return nil, err
	}
	edits := make([]Edit, len(paths))
	for i, path := range paths {
		edits[i] = Edit{path, replacement}
	}
	return q.batch(root, edits, value)
}

// Resolve expands scoped WITH bindings in a MetricsQL query.
func (q *Query) Resolve() (*Query, error) {
	root := q.borrow()
	if root == nil {
		return nil, ErrClosed
	}
	defer q.owner.release()
	if q.opts.Dialect != MetricsQL {
		return nil, errors.New("metricraft: template resolution requires MetricsQL")
	}
	var err *C.McError
	ptr := C.go_resolve(root, q.opts.buildOptions(), C.size_t(q.opts.MaxWork), &err)
	return q.opts.own(ptr, err)
}
