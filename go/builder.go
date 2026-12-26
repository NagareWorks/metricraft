//go:build cgo && amd64 && (linux || windows)

package metricraft

import (
	"errors"
	"fmt"
	"slices"
	"strconv"
	"unicode/utf8"
)

// Builder describes an immutable query. Methods add instructions without
// calling C. Compile validates the entire graph in Rust in a single batch.
type Builder struct{ step *instruction }

type instruction struct {
	op, a, b string
	children []Builder
}

func step(op, a, b string, children ...Builder) Builder {
	return Builder{&instruction{op: op, a: a, b: b, children: children}}
}

// Metric selects a named metric. Use Match for additional label matchers.
func Metric(name string) Builder { return step("metric", name, "") }

// Selector starts a label-only selector. Add one or more matchers with Match.
func Selector() Builder { return step("selector", "", "") }

// Number constructs a scalar literal.
func Number(n float64) Builder { return step("number", strconv.FormatFloat(n, 'g', -1, 64), "") }

// String constructs a string literal. Its value is never interpreted as source.
func String(value string) Builder { return step("string", value, "") }

// Call invokes a query-language function. PromQL histogram_quantiles takes
// the vector first, followed by the label and quantiles.
func Call(name string, args ...Builder) Builder { return step("call", name, "", slices.Clone(args)...) }

// Aggregate applies an aggregation. Parameterized aggregations take the parameter first.
func Aggregate(name string, args ...Builder) Builder {
	return step("aggregate", name, "", slices.Clone(args)...)
}

// Match adds a label matcher with one of =, !=, =~ or !~.
func (q Builder) Match(label, op, value string) Builder {
	switch op {
	case "=", "!=", "=~", "!~":
		return step(op, label, value, q)
	}
	return Builder{}
}

// Range selects samples from the preceding window.
func (q Builder) Range(window string) Builder { return step("range", window, "", q) }

// Subquery evaluates a query over a window. An empty step uses server defaults.
func (q Builder) Subquery(window, resolution string) Builder {
	return step("subquery", window, resolution, q)
}

// Offset shifts the selected samples by a duration.
func (q Builder) Offset(duration string) Builder { return step("offset", duration, "", q) }

// At accepts Unix seconds as text or the query boundary "start" or "end".
func (q Builder) At(time string) Builder { return step("at", time, "", q) }

// Rate computes the per-second rate of a range.
func (q Builder) Rate() Builder { return Call("rate", q) }

// Sum combines series. Use By or Without to group the result.
func (q Builder) Sum() Builder { return Aggregate("sum", q) }

func (q Builder) group(op string, labels []string) Builder {
	children := make([]Builder, 1, len(labels)+1)
	children[0] = q
	for _, s := range labels {
		children = append(children, String(s))
	}
	return step(op, "", "", children...)
}

// By retains grouping labels.
func (q Builder) By(labels ...string) Builder { return q.group("by", labels) }

// Without drops grouping labels.
func (q Builder) Without(labels ...string) Builder { return q.group("without", labels) }

// On selects labels for binary vector matching.
func (q Builder) On(labels ...string) Builder { return q.group("on", labels) }

// Ignoring excludes labels from binary vector matching.
func (q Builder) Ignoring(labels ...string) Builder { return q.group("ignoring", labels) }

// GroupLeft allows many-to-one matches and includes labels from the right.
func (q Builder) GroupLeft(labels ...string) Builder { return q.group("group_left", labels) }

// GroupRight allows one-to-many matches and includes labels from the left.
func (q Builder) GroupRight(labels ...string) Builder { return q.group("group_right", labels) }

// Bool returns numeric comparison results.
func (q Builder) Bool() Builder { return step("bool", "", "", q) }

// Fill supplies a default value for missing samples on both sides of a binary operation.
func (q Builder) Fill(value Builder) Builder { return step("fill", "", "", q, value) }

// Negate changes the sign of each sample.
func (q Builder) Negate() Builder { return step("negate", "", "", q) }

// Binary combines two values. Only binary operators are accepted.
func (q Builder) Binary(op string, right Builder) Builder {
	switch op {
	case "!=":
		op = "compare_ne"
	case "+", "-", "*", "/", "%", "^", "atan2", "==", "<", ">", "<=", ">=",
		"and", "or", "unless", "default", "if", "ifnot", "bitand", "bitor", "bitxor", "</", ">/":
	default:
		return Builder{}
	}
	return step(op, "", "", q, right)
}

// Add adds two series or scalars.
func (q Builder) Add(right Builder) Builder { return q.Binary("+", right) }

// Div divides two series or scalars.
func (q Builder) Div(right Builder) Builder { return q.Binary("/", right) }

// GT filters on a greater-than comparison.
func (q Builder) GT(right Builder) Builder { return q.Binary(">", right) }

// Binding defines a MetricsQL WITH variable or template. Nil Parameters
// define a value. A non-nil slice defines a template, even when empty.
type Binding struct {
	Name       string
	Parameters []string
	Body       Builder
}

// ValueType describes the expected type of a scoped MetricsQL reference.
type ValueType string

const (
	Instant     ValueType = "instant"
	RangeVector ValueType = "range"
	Scalar      ValueType = "scalar"
	Text        ValueType = "string"
)

// Ref references a WITH binding or parameter in its lexical scope.
func Ref(name string, typ ValueType) Builder { return step("reference", name, string(typ)) }

// TemplateCall invokes a named template in its lexical scope.
func TemplateCall(name string, typ ValueType, args ...Builder) Builder {
	return step("template_call", name, string(typ), slices.Clone(args)...)
}

// With binds MetricsQL names to expressions in the receiver.
func (q Builder) With(bindings ...Binding) Builder {
	children := []Builder{q}
	for _, binding := range bindings {
		body := binding.Body
		if binding.Parameters != nil {
			args := make([]Builder, 0, len(binding.Parameters)+1)
			for _, p := range binding.Parameters {
				args = append(args, String(p))
			}
			body = step("template", "", "", append(args, body)...)
		}
		children = append(children, String(binding.Name), body)
	}
	return step("with", "", "", children...)
}

const maxPlanBytes = 4 << 20
const maxSteps = 100000

type plan struct {
	steps []planStep
	data  []byte
	edges []uint
}

// Postorder traversal keeps one slot per distinct instruction. Reusing
// a builder never expands the shared subtree when crossing the boundary.
func (q Builder) plan() (plan, error) {
	type frame struct {
		node  *instruction
		child int
	}
	stack := []frame{{node: q.step}}
	ids := make(map[*instruction]uint)
	var p plan
	for len(stack) > 0 {
		top := &stack[len(stack)-1]
		n := top.node
		if n == nil {
			return plan{}, errors.New("metricraft: invalid operator or empty builder")
		}
		if len(stack)+len(ids) > maxSteps {
			return plan{}, errors.New("metricraft: too many builder steps")
		}
		if top.child < len(n.children) {
			child := n.children[top.child].step
			top.child++
			if _, seen := ids[child]; !seen {
				stack = append(stack, frame{node: child})
			}
			continue
		}
		stack = stack[:len(stack)-1]
		ids[n] = uint(len(ids))
		if len(n.children) > (maxPlanBytes-len(p.data))/8-len(p.edges) {
			return plan{}, errors.New("metricraft: too many builder references")
		}
		for _, c := range n.children {
			p.edges = append(p.edges, ids[c.step])
		}
		for _, s := range [...]string{n.op, n.a, n.b} {
			if len(s) > maxPlanBytes-len(p.data)-8*len(p.edges) {
				return plan{}, errors.New("metricraft: builder plan exceeds 4 MiB")
			}
			if !utf8.ValidString(s) {
				return plan{}, fmt.Errorf("metricraft: invalid UTF-8 at builder step %d", len(p.steps))
			}
			p.data = append(p.data, s...)
		}
		p.steps = append(p.steps, makeStep(n))
	}
	return p, nil
}
