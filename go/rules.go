//go:build cgo && amd64 && (linux || windows)

package metricraft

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

// InspectRules checks each expression using the default limits. The caller
// supplies YAML text. The file name is a label and is never opened.
func InspectRules(filename, source string, dialect Dialect) (RuleFile, error) {
	return Options{Dialect: dialect}.InspectRules(filename, source)
}
