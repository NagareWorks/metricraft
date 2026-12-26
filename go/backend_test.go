package metricraft_test

import (
	"context"
	"encoding/json"
	"net/http"
	"net/url"
	"os"
	"strconv"
	"testing"
	"time"

	mc "github.com/NagareWorks/metricraft/go"
)

// The fixture runner starts both servers with the same synthetic samples.
func TestBackends(t *testing.T) {
	instant := os.Getenv("METRICRAFT_FIXTURE_TIME")
	if instant == "" {
		t.Skip("run python typescript/tests/fixtures.py --go")
	}
	stamp, err := strconv.ParseInt(instant, 10, 64)
	if err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		mode     mc.Dialect
		endpoint string
	}{
		{mc.PromQL, os.Getenv("METRICRAFT_PROM_FIXTURE")},
		{mc.MetricsQL, os.Getenv("METRICRAFT_VM_FIXTURE")},
	} {
		selector := mc.Metric("http_requests_total").Match("job", "=", "api")
		rate := selector.Range("5m").Rate().Sum().By("job")
		if tc.mode == mc.MetricsQL {
			rate = mc.Ref("traffic", mc.Instant).With(mc.Binding{Name: "traffic", Body: rate})
		}
		text, err := rate.Build(tc.mode)
		if err != nil {
			t.Fatal(err)
		}
		params := url.Values{"query": {text}, "start": {strconv.FormatInt(stamp-3600, 10)}, "end": {instant}, "step": {"60"}}
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		req, err := http.NewRequestWithContext(ctx, http.MethodGet, tc.endpoint+"/api/v1/query_range?"+params.Encode(), nil)
		if err != nil {
			t.Fatal(err)
		}
		response, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer response.Body.Close()
		var data struct {
			Status, Error string
			Data          struct {
				Result []struct {
					Metric map[string]string
					Values [][2]json.RawMessage
				}
			}
		}
		if err := json.NewDecoder(response.Body).Decode(&data); err != nil {
			t.Fatal(err)
		}
		if response.StatusCode != http.StatusOK || data.Status != "success" || len(data.Data.Result) != 1 {
			t.Fatalf("%s: HTTP %d, %s, %d results", text, response.StatusCode, data.Error, len(data.Data.Result))
		}
		row := data.Data.Result[0]
		if row.Metric["job"] != "api" || len(row.Values) != 61 {
			t.Fatalf("%s: %v, %d samples", text, row.Metric, len(row.Values))
		}
		for i, pair := range row.Values {
			var timestamp int64
			var value string
			if json.Unmarshal(pair[0], &timestamp) != nil || timestamp != stamp-3600+int64(i)*60 ||
				json.Unmarshal(pair[1], &value) != nil || value != "3" {
				t.Fatalf("%s: sample %d = %s, %s", text, i, pair[0], pair[1])
			}
		}
		t.Logf("%s: %d samples at 3 requests/second", text, len(row.Values))
	}
}
