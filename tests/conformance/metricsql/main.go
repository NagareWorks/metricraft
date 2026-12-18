// Test-only oracle using the upstream MetricsQL parser. No service is started.
package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"sort"
	"strings"

	"github.com/VictoriaMetrics/metricsql"
)

func main() {
	jsonOutput := flag.Bool("json", false, "emit one result per expression")
	flag.Parse()
	var expressions []string
	if err := json.NewDecoder(os.Stdin).Decode(&expressions); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	failed := false
	results := make([]map[string]interface{}, 0, len(expressions))
	for i, expression := range expressions {
		expr, err := metricsql.Parse(expression)
		message := ""
		expanded, canonical := "", ""
		var exactNames, matcherSets [][]string
		if err != nil {
			message = err.Error()
		} else if *jsonOutput {
			expanded = string(expr.AppendString(nil))
			// After WITH expansion only built-in calls remain. A subsequent
			// standalone parse may normalize their case and scalar spelling.
			// Preserve label bytes, duration text and all other syntax.
			metricsql.VisitAll(expr, func(node metricsql.Expr) {
				switch x := node.(type) {
				case *metricsql.FuncExpr:
					x.Name = strings.ToLower(x.Name)
				case *metricsql.AggrFuncExpr:
					x.Name = strings.ToLower(x.Name)
				case *metricsql.NumberExpr:
					*x = metricsql.NumberExpr{N: x.N}
				}
			})
			canonical = string(expr.AppendString(nil))
			// AppendString escapes the metric as runes and loses invalid UTF-8.
			// Compare exact names from the parsed filters in each OR branch.
			if me, ok := expr.(*metricsql.MetricExpr); ok {
				for _, group := range me.LabelFilterss {
					var names, matchers []string
					for _, f := range group {
						matchers = append(matchers, fmt.Sprintf("%x:%t:%t:%x", f.Label, f.IsNegative, f.IsRegexp, f.Value))
						if f.Label == "__name__" && !f.IsNegative && !f.IsRegexp {
							names = append(names, fmt.Sprintf("%x", f.Value))
						}
					}
					sort.Strings(matchers)
					matcherSets = append(matcherSets, matchers)
					exactNames = append(exactNames, names)
				}
			}
		}
		results = append(results, map[string]interface{}{"ok": err == nil, "error": message, "expanded": expanded, "canonical": canonical, "exactNames": exactNames, "matcherSets": matcherSets})
		if err != nil && !*jsonOutput {
			fmt.Fprintf(os.Stderr, "case %d: %s: %v\n", i, expression, err)
			failed = true
		}
	}
	if *jsonOutput {
		if err := json.NewEncoder(os.Stdout).Encode(results); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
		return
	}
	if failed {
		os.Exit(1)
	}
	fmt.Printf("MetricsQL v0.87.6 parsed %d expressions\n", len(expressions))
}
