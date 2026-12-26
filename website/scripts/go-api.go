//go:build ignore

// Read Go declarations without compiling the SDK or linking the native archive.
package main

import (
	"bytes"
	"encoding/json"
	"go/ast"
	"go/format"
	"go/parser"
	"go/token"
	"os"
	"path/filepath"
	"strings"
)

type member struct {
	Name, Type string
}

type entry struct {
	Group, Name, Signature, Doc, Source, Result string
	Line                                        int
	Fields                                      bool
	Members                                     []member
}

var files = token.NewFileSet()

func render(n any) string {
	var b bytes.Buffer
	if err := format.Node(&b, files, n); err != nil {
		panic(err)
	}
	return b.String()
}

func members(list *ast.FieldList) []member {
	out := []member{}
	for _, f := range list.List {
		for _, name := range f.Names {
			out = append(out, member{name.Name, render(f.Type)})
		}
	}
	return out
}

func main() {
	paths, err := filepath.Glob("../go/*.go")
	if err != nil {
		panic(err)
	}
	var entries []entry
	for _, path := range paths {
		if strings.HasSuffix(path, "_test.go") {
			continue
		}
		file, err := parser.ParseFile(files, path, nil, parser.ParseComments)
		if err != nil {
			panic(err)
		}
		ast.FileExports(file)
		add := func(pos token.Pos, e entry) {
			e.Source = "go/" + filepath.Base(path)
			e.Line = files.Position(pos).Line
			if e.Group == "" {
				e.Group = "metricraft"
			}
			entries = append(entries, e)
		}
		for _, decl := range file.Decls {
			switch d := decl.(type) {
			case *ast.FuncDecl:
				e := entry{Name: d.Name.Name, Doc: d.Doc.Text(), Members: members(d.Type.Params)}
				if d.Recv != nil {
					e.Group = strings.TrimPrefix(render(d.Recv.List[0].Type), "*")
				}
				d.Doc, d.Body = nil, nil
				e.Signature = render(d)
				var results []string
				if d.Type.Results != nil {
					for _, r := range d.Type.Results.List {
						results = append(results, render(r.Type))
					}
				}
				e.Result = strings.Join(results, ", ")
				add(d.Pos(), e)
			case *ast.GenDecl:
				var typ string
				for _, spec := range d.Specs {
					switch s := spec.(type) {
					case *ast.TypeSpec:
						e := entry{Name: s.Name.Name, Doc: d.Doc.Text(), Fields: true}
						if st, ok := s.Type.(*ast.StructType); ok {
							e.Members = members(st.Fields)
						}
						e.Signature = "type " + render(s)
						add(s.Pos(), e)
					case *ast.ValueSpec:
						if s.Type != nil {
							typ = render(s.Type)
						}
						for _, name := range s.Names {
							e := entry{Name: name.Name, Fields: true, Doc: d.Doc.Text()}
							// Keep the surrounding declaration for implicit iota values.
							e.Signature = render(d)
							if d.Tok == token.CONST {
								e.Group = typ
								if len(s.Values) == 1 {
									if _, ok := s.Values[0].(*ast.BasicLit); ok {
										e.Signature = "const " + render(s)
									}
								}
							} else {
								e.Signature = "var " + render(s)
							}
							add(name.Pos(), e)
						}
					}
				}
			}
		}
	}
	if err := json.NewEncoder(os.Stdout).Encode(entries); err != nil {
		panic(err)
	}
}
