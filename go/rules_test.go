package metricraft_test

import (
	"os"
	"reflect"
	"strings"
	"testing"

	mc "github.com/NagareWorks/metricraft/go"
)

func TestInspectRules(t *testing.T) {
	data, err := os.ReadFile("../tests/conformance/rules.yaml")
	if err != nil {
		t.Fatal(err)
	}
	file, err := mc.InspectRules("alerts.yml", string(data), mc.PromQL)
	if err != nil {
		t.Fatal(err)
	}
	if file.Path != "alerts.yml" || len(file.Groups) != 2 || file.Groups[0].Name != "服务" || file.Groups[1].Name != "服务" {
		t.Fatalf("unexpected file: %+v", file)
	}
	rules := file.Groups[0].Rules
	if rules[0].Name != rules[1].Name || rules[0].Kind != "alert" || rules[2].Kind != "record" ||
		*rules[0].Diagnostics[0].Span != [2]int{19, 20} || rules[1].Diagnostics[0].Code != "counter.aggregate_before_rate" ||
		len(rules[2].Diagnostics) != 0 || file.Groups[1].Rules[0].Diagnostics[0].Code != "query.dialect" {
		t.Fatalf("unexpected rules: %+v", file)
	}
	for _, group := range file.Groups {
		for _, rule := range group.Rules {
			want, err := mc.Diagnose(rule.Expr, mc.PromQL)
			if err != nil || !reflect.DeepEqual(rule.Diagnostics, want) {
				t.Fatalf("%s: %+v, %v", rule.Name, rule.Diagnostics, err)
			}
		}
	}
	vm, err := (mc.Options{Dialect: mc.MetricsQL}).InspectRules("vm", string(data))
	if err != nil || len(vm.Groups[1].Rules[0].Diagnostics) != 0 {
		t.Fatalf("unexpected VM result: %+v, %v", vm, err)
	}
	if _, err := mc.InspectRules("a\x00b", "groups: [{}]", mc.PromQL); err == nil || !strings.Contains(err.Error(), "a\\0b: groups: [0]: missing group name") {
		t.Fatalf("lost path or diagnostic: %v", err)
	}
	if _, err := mc.InspectRules("bad", "groups: [{name: api}]", mc.PromQL); err == nil {
		t.Fatal("missing rules accepted")
	}
}
