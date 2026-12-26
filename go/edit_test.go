package metricraft_test

import (
	"errors"
	mc "github.com/NagareWorks/metricraft/go"
	"reflect"
	"runtime"
	"strings"
	"testing"
)

func TestFindAndBatch(t *testing.T) {
	base := mc.Metric("up")
	q, err := (mc.Options{}).Compile(base.Add(base).Div(mc.Metric("total")))
	if err != nil {
		t.Fatal(err)
	}
	defer q.Close()
	matches := mc.Filter{Kind: "selector", Name: "up", ValueType: mc.Instant}
	paths, err := q.Find(matches)
	if err != nil || !reflect.DeepEqual(paths, []mc.Path{{0, 0}, {0, 1}}) {
		t.Fatal(paths, err)
	}
	scoped := matches
	scoped.Within = mc.Path{0, 1}
	paths, err = q.Find(scoped)
	if err != nil || !reflect.DeepEqual(paths, []mc.Path{{0, 1}}) {
		t.Fatal(paths, err)
	}
	other := parse(t, mc.Options{}, "active")
	updated, err := q.ReplaceMany([]mc.Edit{{mc.Path{0, 0}, other}, {mc.Path{0, 1}, other}})
	if err != nil {
		t.Fatal(err)
	}
	defer updated.Close()
	if build(t, updated) != "((active + active) / total)" || build(t, q) != "((up + up) / total)" {
		t.Fatal(build(t, updated))
	}
	for _, tc := range []struct {
		filter   mc.Filter
		all      bool
		expected string
	}{
		{matches, true, "((active + active) / total)"},
		{matches, false, "((active + up) / total)"},
		{mc.Filter{Kind: "binary"}, true, "active"},
		{mc.Filter{Name: "absent"}, true, build(t, q)},
	} {
		result, err := q.Rewrite(tc.filter, other, tc.all)
		if err != nil {
			t.Fatal(err)
		}
		if build(t, result) != tc.expected {
			t.Fatal(build(t, result))
		}
		result.Close()
	}
	for _, edits := range [][]mc.Edit{
		{{mc.Path{0}, other}, {mc.Path{0, 1}, other}},
		{{mc.Path{1}, other}, {mc.Path{0}, other}},
		{{mc.Path{1}, other}, {mc.Path{1}, other}},
		{{mc.Path{0, 0}, other}, {mc.Path{1}, nil}},
	} {
		if _, err := q.ReplaceMany(edits); err == nil {
			t.Error("accepted invalid batch")
		}
	}
	old, err := q.At(mc.Path{1})
	if err != nil {
		t.Fatal(err)
	}
	defer old.Close()
	q.Close()
	other.Close()
	if _, err := updated.Rewrite(mc.Filter{Name: "absent"}, other, true); !errors.Is(err, mc.ErrClosed) {
		t.Fatal(err)
	}
	next, err := updated.At(mc.Path{1})
	if err != nil {
		t.Fatal(err)
	}
	defer next.Close()
	if shared, err := old.SharesNode(next); err != nil || !shared {
		t.Fatal(shared, err)
	}
	if _, err := q.Find(matches); !errors.Is(err, mc.ErrClosed) {
		t.Fatal(err)
	}
}

func TestSearchLimits(t *testing.T) {
	q, err := (mc.Options{MaxWork: 2}).Compile(mc.Metric("up").Add(mc.Metric("up")))
	if err != nil {
		t.Fatal(err)
	}
	defer q.Close()
	if _, err := q.Find(mc.Filter{}); err == nil {
		t.Fatal("missing search budget")
	}
	if _, err := q.Find(mc.Filter{Name: "up\x00"}); err == nil {
		t.Fatal("invalid name")
	}
	if _, err := q.ReplaceMany([]mc.Edit{{mc.Path{0}, q}, {mc.Path{1}, q}}); err == nil {
		t.Fatal("missing edit budget")
	}
}

func TestResolve(t *testing.T) {
	q, err := (mc.Options{Dialect: mc.MetricsQL}).Compile(mc.Ref("base", mc.Instant).Sum().With(mc.Binding{Name: "base", Body: mc.Metric("up")}))
	if err != nil {
		t.Fatal(err)
	}
	defer q.Close()
	resolved, err := q.Resolve()
	if err != nil {
		t.Fatal(err)
	}
	defer resolved.Close()
	if !strings.Contains(build(t, q), "WITH") || build(t, resolved) != "sum (up)" {
		t.Fatal(build(t, resolved))
	}
}

func BenchmarkBatchEdit(b *testing.B) {
	q, err := mc.Parse("up + up", mc.PromQL)
	if err != nil {
		b.Fatal(err)
	}
	defer q.Close()
	replacement, err := mc.Parse("active", mc.PromQL)
	if err != nil {
		b.Fatal(err)
	}
	defer replacement.Close()
	edits := []mc.Edit{{mc.Path{0}, replacement}, {mc.Path{1}, replacement}}
	b.ReportAllocs()
	b.ResetTimer()
	before := runtime.NumCgoCall()
	for i := 0; i < b.N; i++ {
		x, err := q.ReplaceMany(edits)
		if err != nil {
			b.Fatal(err)
		}
		x.Close()
	}
	b.ReportMetric(float64(runtime.NumCgoCall()-before)/float64(b.N), "cgo/op")
}
