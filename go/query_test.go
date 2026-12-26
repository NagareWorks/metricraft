package metricraft_test

import (
	"errors"
	"fmt"
	"runtime"
	"strings"
	"sync"
	"testing"

	mc "github.com/NagareWorks/metricraft/go"
)

func parse(t *testing.T, o mc.Options, src string) *mc.Query {
	t.Helper()
	q, err := o.Parse(src)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { q.Close() })
	return q
}

func build(t *testing.T, q *mc.Query) string {
	t.Helper()
	s, err := q.Build()
	if err != nil {
		t.Fatal(err)
	}
	return s
}

func TestEditSavedAlert(t *testing.T) {
	for _, dialect := range []mc.Dialect{mc.PromQL, mc.MetricsQL} {
		o := mc.Options{Dialect: dialect}
		q := parse(t, o, "sum by(job) (rate(requests_total[5m])) > 100")
		before := build(t, q)
		threshold := parse(t, o, "200")
		edited, err := q.ReplaceAt(mc.Path{1}, threshold)
		if err != nil {
			t.Fatal(err)
		}
		defer edited.Close()
		if build(t, q) != before {
			t.Fatal("original changed")
		}
		left, err := q.At(mc.Path{0})
		if err != nil {
			t.Fatal(err)
		}
		nextLeft, err := edited.At(mc.Path{0})
		if err != nil {
			t.Fatal(err)
		}
		if shared, err := left.SharesNode(nextLeft); err != nil || !shared {
			t.Fatalf("sharing: %v, %v", shared, err)
		}
		left.Close()
		nextLeft.Close()
		q.Close()
		threshold.Close()
		got := build(t, edited)
		if got != strings.Replace(before, "> 100", "> 200", 1) || got == before {
			t.Fatalf("bad edit %q", got)
		}
		if build(t, parse(t, o, got)) != got {
			t.Fatal("round trip changed output")
		}
	}
}

func TestDialectFeaturesAndSpans(t *testing.T) {
	if _, err := mc.Parse("up default 0", mc.PromQL); err == nil {
		t.Fatal("accepted MetricsQL")
	}
	if _, err := mc.Parse("up", mc.Dialect(2)); err == nil {
		t.Fatal("accepted invalid dialect")
	}
	if _, err := mc.Parse("up\x00 + down", mc.PromQL); err == nil {
		t.Fatal("truncated source")
	}
	if got := build(t, parse(t, mc.Options{Dialect: mc.MetricsQL}, "up default 0")); !strings.Contains(got, "default") {
		t.Fatal(got)
	}
	for _, tc := range []struct {
		source string
		opts   mc.Options
	}{
		{"limitk(2, up)", mc.Options{ExperimentalFunctions: true}},
		{"a + fill(0) b", mc.Options{BinaryFillModifiers: true}},
	} {
		if _, err := mc.Parse(tc.source, mc.PromQL); err == nil {
			t.Fatalf("implicit feature %q", tc.source)
		}
		text := build(t, parse(t, tc.opts, tc.source))
		if got := build(t, parse(t, tc.opts, text)); got != text {
			t.Fatal(got)
		}
	}
	// The core lexer accepts Unicode letters by default, even without legacy flag 16.
	utf8 := build(t, parse(t, mc.Options{}, "温度"))
	if !strings.Contains(utf8, "温度") {
		t.Fatal(utf8)
	}
	src := "up{job=\"中文\"} ☃"
	var pe *mc.ParseError
	if _, err := mc.Parse(src, mc.PromQL); !errors.As(err, &pe) || src[pe.Start:pe.End] != "☃" {
		t.Fatalf("UTF-8 span: %#v", err)
	}
	if _, err := (mc.Options{MaxInputBytes: 2}).Parse("up + up"); !errors.As(err, &pe) || pe.Kind != mc.Limit {
		t.Fatalf("limit: %v", err)
	}
}

func TestIndependentOwners(t *testing.T) {
	q := parse(t, mc.Options{}, "up")
	alias := *q
	root, err := q.At(nil)
	if err != nil {
		t.Fatal(err)
	}
	defer root.Close()
	if _, err := q.At(mc.Path{1}); err == nil {
		t.Fatal("invalid path accepted")
	}
	if _, err := q.ReplaceAt(make(mc.Path, 1025), root); err == nil {
		t.Fatal("oversized path accepted")
	}
	q.Close()
	alias.Close()
	for _, dead := range []*mc.Query{nil, {}, q, &alias} {
		dead.Close()
		if _, err := dead.Build(); !errors.Is(err, mc.ErrClosed) {
			t.Fatalf("build: %v", err)
		}
		if _, err := root.ReplaceAt(nil, dead); !errors.Is(err, mc.ErrClosed) {
			t.Fatalf("replace: %v", err)
		}
	}
	if build(t, root) != "up" {
		t.Fatal("independent root invalidated")
	}
}

func TestConcurrentReadAndClose(t *testing.T) {
	q := parse(t, mc.Options{}, "up + up")
	start := make(chan struct{})
	var w sync.WaitGroup
	for i := 0; i < 16; i++ {
		w.Add(1)
		go func() {
			defer w.Done()
			<-start
			for j := 0; j < 100; j++ {
				if j == 50 {
					q.Close()
				}
				child, err := q.ReplaceAt(nil, q)
				if errors.Is(err, mc.ErrClosed) {
					return
				}
				if err != nil {
					t.Error(err)
					return
				}
				s, err := child.Build()
				child.Close()
				if err != nil || s != "(up + up)" {
					t.Errorf("read: %q, %v", s, err)
					return
				}
				runtime.Gosched()
			}
		}()
	}
	close(start)
	w.Wait()
	if _, err := q.Build(); !errors.Is(err, mc.ErrClosed) {
		t.Fatal(err)
	}
}

func TestThreadLocalErrors(t *testing.T) {
	var w sync.WaitGroup
	for i := 0; i < 16; i++ {
		w.Add(1)
		go func() {
			defer w.Done()
			for j := 0; j < 100; j++ {
				name := fmt.Sprintf("missing_%d_%d_func", i, j)
				_, err := mc.Parse(name+"(up)", mc.PromQL)
				var pe *mc.ParseError
				if !errors.As(err, &pe) || !strings.Contains(pe.Message, name) {
					t.Errorf("error for %s: %v", name, err)
					return
				}
			}
		}()
	}
	w.Wait()
}
