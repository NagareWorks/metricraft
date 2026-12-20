# Query playground

## Try the default data

At 600 seconds the two production API instances handle about 4.78 requests
per second together. The worker handles 1. Try these changes one at a time.

1. Set **Value filter** to **Greater than** and **Threshold** to `2`. Click
   **Run query**. Only `api` remains in the table.
2. Change **Window (seconds)** from `300` to `60` and run again. The API
   rate is now 5. One counter reset falls inside the five-minute window
   but outside the last minute.
3. Click **Try regex filters**. The form selects instances matching
   `api-.*` and excludes `staging` and `development`. Watch the Python, TypeScript
   and PromQL change together.

The table shows a single point in time. The chart repeats the calculation
every 30 seconds up to that point. Edit the JSON under **Sample data** to
try your own values.

## Reopen a saved query

Click **Open a saved query**, paste the text below and click **Load into form**.

```promql
sum by (service) (rate(http_requests_total{environment="production"}[5m]))
```

A five-minute window appears as `300` seconds. The original stays in the editor.
After changing the form, use **Copy PromQL** for the new query or **Copy text**
for the text in the editor.

Some queries need more than one metric or a step the form can’t express.
They stay in the editor. Select **MetricsQL** to check a MetricsQL query
there too. **Run query** always uses the PromQL form and local samples.

See [how to handle form inputs](configurable-query-contract.md) or
[send a query to your server](client-guide.md).
