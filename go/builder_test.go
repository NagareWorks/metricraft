package metricraft_test

import (
	"errors"
	"runtime"
	"strings"
	"testing"

	mc "github.com/NagareWorks/metricraft/go"
)

func traffic() mc.Builder {
	return mc.Metric("http_requests_total").Match("job", "=", "api").Range("5m").Rate().Sum().By("job")
}

func TestBuilder(t *testing.T) {
	for _, tc := range []struct {
		q    mc.Builder
		want string
	}{
		{traffic().GT(mc.Number(100)), "(sum by (job) (rate(http_requests_total{job=\"api\"}[5m])) > 100)"},
		{mc.Metric("up").At("end").Offset("1m"), "up @ end() offset 1m"},
		{mc.Selector().Match("job", "=~", "api|web"), "{job=~\"api|web\"}"},
		{mc.Metric("up").Negate(), "-(up)"},
		{mc.Call("max_over_time", mc.Metric("up").Sum().Subquery("1h", "5m")), "max_over_time((sum (up))[1h:5m])"},
		{mc.Aggregate("topk", mc.Number(5), mc.Metric("up")).Without("region"), "topk without (region) (5, up)"},
		{mc.Metric("up").Binary("!=", mc.Number(0)).Bool(), "(up != bool 0)"},
		{mc.Metric("up").Div(mc.Metric("total")).On("job").GroupLeft("region"), "(up / on (job) group_left (region) total)"},
	} {
		got, err := tc.q.Build(mc.PromQL)
		if err != nil || got != tc.want {
			t.Errorf("got %q, %v; want %q", got, err, tc.want)
		}
	}
}

func TestBuilderSharing(t *testing.T) {
	base := traffic()
	root, err := (mc.Options{}).Compile(base.Div(base))
	if err != nil {
		t.Fatal(err)
	}
	defer root.Close()
	a, err := root.At(mc.Path{0})
	if err != nil {
		t.Fatal(err)
	}
	defer a.Close()
	b, err := root.At(mc.Path{1})
	if err != nil {
		t.Fatal(err)
	}
	defer b.Close()
	if shared, err := a.SharesNode(b); err != nil || !shared {
		t.Fatal(shared, err)
	}
	if got := build(t, root); !strings.Contains(got, " / ") {
		t.Fatal(got)
	}
	root.Close()
	if _, err := root.Build(); !errors.Is(err, mc.ErrClosed) {
		t.Fatalf("cached output after Close: %v", err)
	}
	if build(t, a) != build(t, b) {
		t.Fatal("input release invalidated a child")
	}
}

func TestDiscardCompiledQuery(t *testing.T) {
	// Exercise finalizer cleanup under -race when callers omit Close.
	b := traffic()
	for i := 0; i < 32; i++ {
		if _, err := (mc.Options{}).Compile(b); err != nil {
			t.Fatal(err)
		}
	}
	runtime.GC()
	runtime.GC()
}

func TestTemplateScope(t *testing.T) {
	q := mc.TemplateCall("per_job", mc.Instant, mc.Metric("up")).With(mc.Binding{
		Name: "per_job", Parameters: []string{"series"}, Body: mc.Ref("series", mc.Instant).Sum().By("job"),
	})
	text, err := q.Build(mc.MetricsQL)
	if err != nil {
		t.Fatal(err)
	}
	if text != "WITH (per_job(series) = sum by (job) (series)) (per_job(up))" {
		t.Fatal(text)
	}
	if build(t, parse(t, mc.Options{Dialect: mc.MetricsQL}, text)) != text {
		t.Fatal(text)
	}
	if _, err := q.Build(mc.PromQL); err == nil {
		t.Fatal("template accepted by PromQL")
	}
	if _, err := mc.Ref("series", mc.Instant).Build(mc.MetricsQL); err == nil {
		t.Fatal("unbound reference")
	}
}

func TestInvalidBuilder(t *testing.T) {
	q := mc.Metric("up")
	for _, invalid := range []mc.Builder{
		{}, q.Match("job", "offset", "1h"), q.Binary("aggregate", q), q.Match("job", "=", "\xff"),
		q.Range("5m").Range("1h"), mc.Call("sum", q), mc.Aggregate("rate", q), q.Binary("default", mc.Number(0)),
		q.Match("job", "=", "x").Add(mc.Builder{}),
	} {
		if text, err := invalid.Build(mc.PromQL); err == nil {
			t.Errorf("unexpected query: %q", text)
		}
	}
	if _, err := (mc.Options{MaxOutputBytes: 1}).Compile(q); err == nil {
		t.Fatal("ignored output budget")
	}
	for i := 0; i < 35; i++ {
		q = q.Add(q)
	}
	if _, err := q.Build(mc.PromQL); err == nil {
		t.Fatal("ignored expansion budget")
	}
}

func TestCompileInputs(t *testing.T) {
	args := []mc.Builder{mc.Metric("up")}
	b := mc.Aggregate("sum", args...)
	args[0] = mc.Metric("down")
	if text, err := b.Build(mc.PromQL); err != nil || text != "sum (up)" {
		t.Fatal(text, err)
	}
	optional := mc.Metric("a").Add(mc.Metric("b")).Fill(mc.Number(0))
	if _, err := optional.Build(mc.PromQL); err == nil {
		t.Fatal("implicit fill feature")
	}
	q, err := (mc.Options{BinaryFillModifiers: true}).Compile(optional)
	if err != nil {
		t.Fatal(err)
	}
	defer q.Close()
	if got := build(t, q); !strings.Contains(got, "fill") {
		t.Fatal(got)
	}
	if _, err := mc.Metric(strings.Repeat("a", 4<<20)).Build(mc.PromQL); err == nil {
		t.Fatal("ignored plan limit")
	}
}

func BenchmarkBuild(b *testing.B) {
	// Exclude ABI discovery from the steady-state cgo call count.
	if _, err := traffic().Build(mc.PromQL); err != nil {
		b.Fatal(err)
	}
	b.ReportAllocs()
	b.ResetTimer()
	before := runtime.NumCgoCall()
	for i := 0; i < b.N; i++ {
		if _, err := traffic().GT(mc.Number(100)).Build(mc.PromQL); err != nil {
			b.Fatal(err)
		}
	}
	b.ReportMetric(float64(runtime.NumCgoCall()-before)/float64(b.N), "cgo/op")
}
