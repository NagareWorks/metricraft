package metricraft_test

import (
	"encoding/json"
	"errors"
	"os"
	"reflect"
	"testing"

	mc "github.com/NagareWorks/metricraft/go"
)

func TestSharedDiagnostics(t *testing.T) {
	data, err := os.ReadFile("../tests/conformance/diagnostics.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Text, Dialect string
		Expected      []mc.Diagnostic
	}
	if err := json.Unmarshal(data, &cases); err != nil {
		t.Fatal(err)
	}
	for _, c := range cases {
		dialect := mc.PromQL
		if c.Dialect == "metricsql" {
			dialect = mc.MetricsQL
		}
		got, err := mc.Diagnose(c.Text, dialect)
		if err != nil {
			t.Fatalf("%s: %v", c.Text, err)
		}
		if len(got) == 0 || got[0].Severity != "error" {
			q := parse(t, mc.Options{Dialect: dialect}, c.Text)
			if issues, err := q.Diagnose(); err != nil || !reflect.DeepEqual(got, issues) {
				t.Fatalf("%s: inconsistent AST report %v %v", c.Text, issues, err)
			}
		}
		for i := range got {
			if got[i].Reason == "" {
				t.Fatal("missing diagnostic reason")
			}
			got[i].Reason = ""
		}
		if !reflect.DeepEqual(got, c.Expected) {
			t.Fatalf("%s: got %+v, want %+v", c.Text, got, c.Expected)
		}
	}
}

func TestDiagnosticLifetime(t *testing.T) {
	opts := mc.Options{BinaryFillModifiers: true}
	if issues, err := opts.Diagnose("a + fill(0) b"); err != nil || len(issues) != 0 {
		t.Fatal(issues, err)
	}
	if _, err := opts.Diagnose("\xff"); err == nil {
		t.Fatal("invalid UTF-8 accepted")
	}
	rate := mc.Metric("requests_total").Sum().Subquery("5m", "1m").Rate()
	q, err := opts.Compile(rate.Add(rate))
	if err != nil {
		t.Fatal(err)
	}
	defer q.Close()
	got, err := q.Diagnose()
	if err != nil || len(got) != 2 {
		t.Fatal(got, err)
	}
	got[0].Path[0] = 42
	again, err := q.Diagnose()
	if err != nil || again[0].Path[0] != 0 || again[1].Path[0] != 1 {
		t.Fatal(again, err)
	}
	q.Close()
	if _, err := q.Diagnose(); !errors.Is(err, mc.ErrClosed) {
		t.Fatal(err)
	}
	if again[0].Code != "counter.aggregate_before_rate" {
		t.Fatal(again)
	}
}

func TestDiagnosticDepth(t *testing.T) {
	if issues, err := (mc.Options{MaxDepth: 129}).Diagnose("up"); err == nil || issues != nil {
		t.Fatal("invalid depth must fail the call", issues, err)
	}
	if issues, err := (mc.Options{MaxDepth: 1}).Diagnose("abs(abs(up))"); err != nil || len(issues) != 1 || issues[0].Code != "query.limit" {
		t.Fatal("valid depth exceeded by query", issues, err)
	}
}
