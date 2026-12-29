//go:build cgo && amd64 && (linux || windows)

package metricraft

/*
#include "bridge.h"
*/
import "C"

import (
	"encoding/json"
	"errors"
	"unsafe"
)

// RuleFile is a detached snapshot of one YAML document in source order.
// Use zero-based group and rule indexes to distinguish repeated names.
type RuleFile struct {
	Path   string
	Groups []RuleGroup
}

// RuleGroup contains the rules of one group, including invalid expressions.
type RuleGroup struct {
	Name  string
	Rules []Rule
}

// Rule describes an alert or recording rule. Diagnostic spans refer to the
// decoded Expr in UTF-8 bytes. No native handles need to be closed.
type Rule struct {
	Kind        string
	Name        string
	Expr        string
	Diagnostics []Diagnostic
}

// RuleEdit targets one original position. The caller retains the query.
type RuleEdit struct {
	Group, Rule uint
	Replacement *Query
}

// RuleChange compares the decoded expressions of a changed rule.
type RuleChange struct {
	Group, Rule   uint
	Kind, Name    string
	Before, After string
}

// RulePreview holds a candidate document and its changes in file order.
// Neither the preview nor its changes own any native handles.
type RulePreview struct {
	Source  string
	Changes []RuleChange
}

// PreviewRules checks an atomic batch with default limits without writing a file.
func PreviewRules(filename, source string, edits []RuleEdit, dialect Dialect) (RulePreview, error) {
	return Options{Dialect: dialect}.PreviewRules(filename, source, edits)
}

// PreviewRules validates the modified YAML and reparses changed expressions
// with the target dialect and limits. Any failure returns a zero preview.
func (o Options) PreviewRules(filename, source string, edits []RuleEdit) (RulePreview, error) {
	if err := o.validate(); err != nil {
		return RulePreview{}, err
	}
	if len(edits) > 100000 {
		return RulePreview{}, errors.New("metricraft: too many rule edits")
	}
	batch := make([]C.McRuleEdit, len(edits))
	retained := make([]*owner, 0, len(edits))
	defer func() {
		for _, h := range retained {
			h.release()
		}
	}()
	for i, edit := range edits {
		ptr := edit.Replacement.borrow()
		if ptr == nil {
			return RulePreview{}, ErrClosed
		}
		retained = append(retained, edit.Replacement.owner)
		batch[i] = C.McRuleEdit{group: C.size_t(edit.Group), rule: C.size_t(edit.Rule), replacement: ptr}
	}
	var err *C.McError
	text := C.go_preview_rules((*C.uint8_t)(unsafe.Pointer(unsafe.StringData(filename))), C.size_t(len(filename)),
		(*C.uint8_t)(unsafe.Pointer(unsafe.StringData(source))), C.size_t(len(source)),
		C.uint32_t(o.Dialect), o.parseOptions(), unsafe.SliceData(batch), C.size_t(len(batch)), &err)
	if text == nil {
		return RulePreview{}, nativeError(err)
	}
	defer C.mc_string_free(text)
	var result RulePreview
	if err := json.Unmarshal([]byte(C.GoString(text)), &result); err != nil {
		return RulePreview{}, err
	}
	return result, nil
}

// InspectRules checks each expression using the default limits. The caller
// supplies YAML text. The file name is a label and is never opened.
func InspectRules(filename, source string, dialect Dialect) (RuleFile, error) {
	return Options{Dialect: dialect}.InspectRules(filename, source)
}
