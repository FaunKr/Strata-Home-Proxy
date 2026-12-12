# Tool-call counters are missing on the metrics endpoint

We watch this proxy in Prometheus and Grafana, scraping the proxy's metrics
endpoint. Strata counts the tool calls it could not read (`<tool_call>`
blocks returned as text) and the damaged tool-call arguments it repaired.
Neither counter shows up in a scrape, so the panels for them stay empty,
while Strata itself prints both.

What we need:

- `strata:tool_calls_unread_total` and `strata:tool_args_repaired_total` in
  every scrape, under Strata's own names, with Strata's help text and type
  `counter`, and without labels, so queries written against Strata's names
  keep working.
- The values Strata prints while Strata is up.
- While the PC sleeps, Strata does not answer or answers with an error, or
  does not print one of the two, the counter shows the last value read, so
  Prometheus sees no reset on every sleep and wake cycle. Before the proxy
  read a value since it started, it shows 0, so both lines are there from the
  first scrape. A value Strata prints replaces the last one, also a lower one:
  Strata's counter resets when Strata restarts.
- A key that hides the model gets the same counters; they carry no model
  name. The other lines of Strata's prometheus answer (`llamacpp:*` and the
  other `strata:*` figures) must not appear a second time, because the scrape
  already carries those figures from the lines the proxy passes through.
- The metrics documentation lists the two counters and when they show the
  last value read.

To see it: scrape the metrics endpoint with any API key and look for the two
names; today they are absent. The proxy's integration tests for metrics
(`cargo test -p strata-nas-proxy --test integration metrics::`) pass today
without either counter.
