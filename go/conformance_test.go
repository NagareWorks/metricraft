package metricraft_test

import (
	"encoding/json"
	"errors"
	"os"
	"testing"

	mc "github.com/NagareWorks/metricraft/go"
)

func TestSharedQueries(t *testing.T) {
	data, err := os.ReadFile("testdata/queries.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Dialect, Input, Output, Error string
		Start, End                    int
	}
	if err := json.Unmarshal(data, &cases); err != nil {
		t.Fatal(err)
	}
	modes := map[string]mc.Dialect{"promql": mc.PromQL, "metricsql": mc.MetricsQL}
	kinds := map[string]mc.ErrorKind{"syntax": mc.Syntax, "validation": mc.Validation, "dialect": mc.DialectError}
	for _, tc := range cases {
		t.Run(tc.Dialect+"/"+tc.Input, func(t *testing.T) {
			mode, ok := modes[tc.Dialect]
			if !ok {
				t.Fatal(tc.Dialect)
			}
			q, err := mc.Parse(tc.Input, mode)
			if tc.Error != "" {
				var pe *mc.ParseError
				if !errors.As(err, &pe) || pe.Kind != kinds[tc.Error] || pe.Start != tc.Start || pe.End != tc.End {
					t.Fatalf("wrong rejection: %#v", err)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			defer q.Close()
			if got := build(t, q); got != tc.Output {
				t.Fatalf("got %q, want %q", got, tc.Output)
			}
		})
	}
}
