//go:build cgo && amd64 && (linux || windows)

// Package metricraft builds and edits immutable PromQL and MetricsQL queries
// with the MetriCraft Rust core. Building requires cgo and libmetricraft_ffi.a.
package metricraft

import (
	"errors"
	"fmt"
)

// Dialect determines the language used to parse, validate and render a query.
type Dialect uint32

const (
	PromQL Dialect = iota
	MetricsQL
)

// Options is copied into each new root. Zero limits select the native defaults.
// The zero value uses PromQL with optional language features disabled.
type Options struct {
	Dialect                                     Dialect
	ExperimentalFunctions                       bool
	BinaryFillModifiers                         bool
	MaxInputBytes, MaxTokens, MaxDepth, MaxWork uint
	MaxOutputBytes, MaxExpandedNodes            uint
}

// Diagnostic describes a query error or warning. Path is non-nil for an
// AST occurrence (empty for the root). Otherwise Span holds a half-open
// UTF-8 byte range in the original query. The result owns its data.
type Diagnostic struct {
	Code     string
	Severity string
	Reason   string
	Path     Path
	Span     *[2]int
}

// Diagnose checks saved text with the same defaults as Parse.
func Diagnose(text string, dialect Dialect) ([]Diagnostic, error) {
	return Options{Dialect: dialect}.Diagnose(text)
}

// ErrorKind identifies the reason the native parser rejected a query.
type ErrorKind uint32

const (
	Syntax ErrorKind = iota + 1
	Validation
	DialectError
	Unsupported
	Limit
	Other
)

// ParseError describes an end-exclusive UTF-8 byte span in the original input.
type ParseError struct {
	Kind       ErrorKind
	Start, End int
	Message    string
}

func (e *ParseError) Error() string { return e.Message }

// ErrClosed indicates a nil, uninitialized or closed query.
var ErrClosed = errors.New("metricraft: query is closed")

// Query owns an immutable native expression. Copies share one lifetime.
// Operations may run concurrently with each other and Close. Derived handles
// have independent lifetimes and may outlive every input.
type Query struct {
	owner *owner
	opts  Options
}

// Parse reads a saved query with default limits and no experimental flags.
func Parse(text string, dialect Dialect) (*Query, error) {
	return Options{Dialect: dialect}.Parse(text)
}

func (o Options) validate() error {
	if o.Dialect != PromQL && o.Dialect != MetricsQL {
		return fmt.Errorf("metricraft: invalid dialect %d", o.Dialect)
	}
	return checkABI()
}

// Path indexes expression children from the root. An empty path selects the root.
type Path []uint
