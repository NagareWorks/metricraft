// Extract literal WITH query inputs from the pinned module without running its tests.
package main

import (
	"encoding/json"
	"fmt"
	"go/ast"
	"go/parser"
	"go/token"
	"os"
	"regexp"
	"strconv"
)

type sample struct {
	Line  int
	Valid bool
	Query string
}

func main() {
	files := token.NewFileSet()
	source, err := parser.ParseFile(files, "parser_test.go", os.Stdin, 0)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	with := regexp.MustCompile("(?i)\\bwith\\s*\\(")
	// Some negative cases omit the opening parenthesis. A bare WITH
	// can also be a valid metric, so widen only the error corpus.
	malformed := regexp.MustCompile("(?i)^\\s*with\\s+\\S")
	var cases []sample
	for _, decl := range source.Decls {
		fn, ok := decl.(*ast.FuncDecl)
		if !ok || (fn.Name.Name != "TestParseSuccess" && fn.Name.Name != "TestParseError") {
			continue
		}
		valid := fn.Name.Name == "TestParseSuccess"
		for _, stmt := range fn.Body.List {
			expr, ok := stmt.(*ast.ExprStmt)
			if !ok {
				continue
			}
			call, ok := expr.X.(*ast.CallExpr)
			if !ok || len(call.Args) == 0 {
				continue
			}
			helper, ok := call.Fun.(*ast.Ident)
			if !ok || (valid && helper.Name != "same" && helper.Name != "another") || (!valid && helper.Name != "f") {
				continue
			}
			literal, ok := call.Args[0].(*ast.BasicLit)
			if !ok || literal.Kind != token.STRING {
				continue
			}
			query, err := strconv.Unquote(literal.Value)
			if err != nil {
				fmt.Fprintln(os.Stderr, err)
				os.Exit(1)
			}
			if with.MatchString(query) || (!valid && malformed.MatchString(query)) {
				cases = append(cases, sample{files.PositionFor(literal.Pos(), false).Line, valid, query})
			}
		}
	}
	if err := json.NewEncoder(os.Stdout).Encode(cases); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
