// Test-only oracle using the upstream MetricsQL parser. No service is started.
package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"os"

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
		expanded := ""
		var exactNames [][]string
		if err != nil {
			message = err.Error()
		} else if *jsonOutput {
			expanded = string(expr.AppendString(nil))
			// AppendString escapes the metric as runes and loses invalid UTF-8.
			// Compare exact names from the parsed filters in each OR branch.
			if me, ok := expr.(*metricsql.MetricExpr); ok {
				for _, group := range me.LabelFilterss {
					var names []string
					for _, f := range group {
						if f.Label == "__name__" && !f.IsNegative && !f.IsRegexp {
							names = append(names, fmt.Sprintf("%x", f.Value))
						}
					}
					exactNames = append(exactNames, names)
				}
			}
		}
		results = append(results, map[string]interface{}{"ok": err == nil, "error": message, "expanded": expanded, "exactNames": exactNames})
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
