package metricraft_test

import (
	"fmt"
	"log"

	mc "github.com/NagareWorks/metricraft/go"
)

func ExampleQuery_ReplaceAt() {
	alert, err := mc.Parse("sum(rate(requests_total[5m])) > 100", mc.PromQL)
	if err != nil {
		log.Fatal(err)
	}
	defer alert.Close()
	threshold, err := mc.Parse("200", mc.PromQL)
	if err != nil {
		log.Fatal(err)
	}
	defer threshold.Close()

	updated, err := alert.ReplaceAt(mc.Path{1}, threshold)
	if err != nil {
		log.Fatal(err)
	}
	defer updated.Close()
	text, err := updated.Build()
	if err != nil {
		log.Fatal(err)
	}
	fmt.Println(text)
	// Output: (sum (rate(requests_total[5m])) > 200)
}
