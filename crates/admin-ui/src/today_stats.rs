//! What the overview's "today" tiles show, summed from the request-log rows
//! the deck follows. Pure, so the numbers are tested without a browser.

use crate::api::{RequestRow, RequestState};

/// A row belongs to today when its `time` starts with the hour: the proxy
/// writes `14:03:27` for today and `17.10. 14:03:27` for an older day.
pub fn is_today(row: &RequestRow) -> bool {
    row.time.get(2..3) == Some(":")
}

/// The hour of the day a row's `time` names, `14` for `14:03:27`; `None`
/// when the text does not start with an hour.
fn hour(row: &RequestRow) -> Option<usize> {
    row.time
        .get(0..2)
        .and_then(|h| h.parse().ok())
        .filter(|h| *h < 24)
}

/// The total speed over rows: Σ tokens ÷ Σ time, the way the Requests page
/// sums it, so a row without numbers adds no tokens without time.
fn speed(tokens: u64, ms: f64) -> Option<f64> {
    (tokens > 0 && ms > 0.0).then_some(tokens as f64 * 1000.0 / ms)
}

/// What the overview's four "today" tiles sum from the rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TodayStats {
    /// Today's rows, running and finished alike.
    pub count: usize,
    /// Σ cached ÷ Σ prompt tokens, over today's rows that report both.
    pub cached_pct: Option<f64>,
    /// Σ generation tokens ÷ Σ generation time, over the finished rows
    /// that have both.
    pub generation_tok_s: Option<f64>,
    /// The same over the prompt.
    pub prefill_tok_s: Option<f64>,
    /// Today's requests per hour of the day, 24 entries.
    pub hourly: Vec<u64>,
    /// Mean generation tok/s per hour; `None` for an hour no finished row
    /// with both numbers falls into.
    pub speed_hourly: Vec<Option<f64>>,
}

impl TodayStats {
    pub fn from_rows(rows: &[RequestRow]) -> Self {
        let mut hourly = [0u64; 24];
        let mut hour_tokens = [0u64; 24];
        let mut hour_ms = [0f64; 24];
        let mut cached = 0u64;
        let mut prompt = 0u64;
        let mut gen_tokens = 0u64;
        let mut gen_ms = 0f64;
        let mut pre_tokens = 0u64;
        let mut pre_ms = 0f64;
        let mut count = 0;
        for row in rows.iter().filter(|r| is_today(r)) {
            count += 1;
            let h = hour(row);
            if let Some(h) = h {
                hourly[h] += 1;
            }
            if let (Some(c), Some(p)) = (row.cached_tokens, row.prompt_tokens) {
                cached += c;
                prompt += p;
            }
            if row.state != RequestState::Finished {
                continue;
            }
            if let (Some(tokens), Some(ms)) = (row.generation_tokens, row.generation_ms) {
                if let Some(h) = h {
                    hour_tokens[h] += tokens;
                    hour_ms[h] += ms;
                }
                gen_tokens += tokens;
                gen_ms += ms;
            }
            if let (Some(tokens), Some(ms)) = (row.prefill_tokens, row.prefill_ms) {
                pre_tokens += tokens;
                pre_ms += ms;
            }
        }
        TodayStats {
            count,
            cached_pct: (prompt > 0).then_some(cached as f64 * 100.0 / prompt as f64),
            generation_tok_s: speed(gen_tokens, gen_ms),
            prefill_tok_s: speed(pre_tokens, pre_ms),
            hourly: hourly.to_vec(),
            speed_hourly: (0..24).map(|h| speed(hour_tokens[h], hour_ms[h])).collect(),
        }
    }
}

/// One model's speed over today's finished rows.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelSpeed {
    /// The model as Strata named it.
    pub model: String,
    pub requests: usize,
    pub generation_tok_s: Option<f64>,
    pub prefill_tok_s: Option<f64>,
}

/// Today's finished rows by model, the busiest model first; the wall's
/// "Speed by model" card shows them in this order.
pub fn speed_by_model(rows: &[RequestRow]) -> Vec<ModelSpeed> {
    #[derive(Default)]
    struct Sums {
        requests: usize,
        prefill_tokens: u64,
        prefill_ms: f64,
        generation_tokens: u64,
        generation_ms: f64,
    }
    let mut sums = std::collections::BTreeMap::<&str, Sums>::new();
    for row in rows
        .iter()
        .filter(|r| is_today(r))
        .filter(|r| r.state == RequestState::Finished)
    {
        let Some(model) = row.model.as_deref() else {
            continue;
        };
        let s = sums.entry(model).or_default();
        s.requests += 1;
        if let (Some(_), Some(tokens), Some(ms)) = (
            row.generation_tok_s(),
            row.generation_tokens,
            row.generation_ms,
        ) {
            s.generation_tokens += tokens;
            s.generation_ms += ms;
        }
        if let (Some(_), Some(tokens), Some(ms)) =
            (row.prefill_tok_s(), row.prefill_tokens, row.prefill_ms)
        {
            s.prefill_tokens += tokens;
            s.prefill_ms += ms;
        }
    }
    let mut models: Vec<ModelSpeed> = sums
        .into_iter()
        .map(|(model, s)| ModelSpeed {
            model: model.to_string(),
            requests: s.requests,
            generation_tok_s: speed(s.generation_tokens, s.generation_ms),
            prefill_tok_s: speed(s.prefill_tokens, s.prefill_ms),
        })
        .collect();
    models.sort_by(|a, b| {
        b.requests
            .cmp(&a.requests)
            .then_with(|| a.model.cmp(&b.model))
    });
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u64, time: &str) -> RequestRow {
        RequestRow {
            id,
            at: 1_000 + id,
            time: time.into(),
            key: "App".into(),
            model: Some("m".into()),
            ..RequestRow::default()
        }
    }

    fn finished(mut r: RequestRow) -> RequestRow {
        r.state = RequestState::Finished;
        r
    }

    fn timed(mut r: RequestRow, prefill: (u64, f64), generation: (u64, f64)) -> RequestRow {
        r.prefill_tokens = Some(prefill.0);
        r.prefill_ms = Some(prefill.1);
        r.generation_tokens = Some(generation.0);
        r.generation_ms = Some(generation.1);
        r
    }

    fn with_model(id: u64, model: &str) -> RequestRow {
        let mut r = row(id, "12:00:00");
        r.model = Some(model.into());
        r
    }

    #[test]
    fn a_row_from_an_older_day_is_not_part_of_today() {
        let rows = [row(1, "14:03:27"), row(2, "17.10. 14:03:27")];
        let stats = TodayStats::from_rows(&rows);
        assert_eq!(stats.count, 1);
        assert_eq!(stats.hourly[14], 1);
    }

    #[test]
    fn today_counts_running_and_finished_rows_alike() {
        let rows = [row(1, "14:03:27"), finished(row(2, "14:05:27"))];
        assert_eq!(TodayStats::from_rows(&rows).count, 2);
    }

    #[test]
    fn cached_percent_is_total_cached_over_total_prompt() {
        let mut a = finished(row(1, "14:03:27"));
        a.cached_tokens = Some(50);
        a.prompt_tokens = Some(100);
        let mut b = finished(row(2, "14:04:27"));
        b.cached_tokens = Some(0);
        b.prompt_tokens = Some(300);
        // 50 of 400, not the mean of 50% and 0%.
        let stats = TodayStats::from_rows(&[a, b]);
        assert_eq!(stats.cached_pct, Some(12.5));
    }

    #[test]
    fn speed_is_total_tokens_over_total_time() {
        // 10 tokens in 1 s and 1000 tokens in 9 s: 1010 in 10 s, not the
        // mean of 10 and 111 tok/s.
        let rows = [
            timed(finished(row(1, "14:03:27")), (0, 0.0), (1000, 9000.0)),
            timed(finished(row(2, "14:04:27")), (0, 0.0), (10, 1000.0)),
        ];
        let stats = TodayStats::from_rows(&rows);
        assert_eq!(stats.generation_tok_s, Some(101.0));
    }

    #[test]
    fn hourly_counts_follow_the_hour_in_the_time_text() {
        let rows = [
            finished(row(1, "00:59:27")),
            finished(row(2, "09:00:27")),
            finished(row(3, "09:30:27")),
            finished(row(4, "23:59:27")),
        ];
        let stats = TodayStats::from_rows(&rows);
        assert_eq!(stats.hourly.len(), 24);
        assert_eq!(stats.hourly[0], 1);
        assert_eq!(stats.hourly[9], 2);
        assert_eq!(stats.hourly[23], 1);
    }

    #[test]
    fn an_hour_without_a_finished_row_has_no_speed() {
        let rows = [timed(finished(row(1, "09:00:27")), (0, 0.0), (100, 1000.0))];
        let stats = TodayStats::from_rows(&rows);
        assert_eq!(stats.speed_hourly.len(), 24);
        assert_eq!(stats.speed_hourly[9], Some(100.0));
        assert_eq!(stats.speed_hourly[10], None);
    }

    #[test]
    fn speed_by_model_puts_the_busiest_model_first() {
        let rows = [
            timed(finished(with_model(1, "b")), (0, 0.0), (100, 1000.0)),
            timed(finished(with_model(2, "a")), (0, 0.0), (200, 1000.0)),
            timed(finished(with_model(3, "a")), (0, 0.0), (300, 1000.0)),
        ];
        let models = speed_by_model(&rows);
        let names: Vec<&str> = models.iter().map(|m| m.model.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(models[0].requests, 2);
        // a: 500 tokens in 2 s.
        assert_eq!(models[0].generation_tok_s, Some(250.0));
    }

    #[test]
    fn a_model_with_only_running_rows_stays_off_the_card() {
        let mut running = with_model(1, "a");
        running.state = RequestState::Running;
        assert!(speed_by_model(&[running]).is_empty());
    }

    #[test]
    fn a_finished_row_without_numbers_counts_as_a_request_without_a_speed() {
        let models = speed_by_model(&[with_model(1, "a")]);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].requests, 1);
        assert_eq!(models[0].generation_tok_s, None);
    }

    #[test]
    fn rows_from_older_days_stay_out_of_speed_by_model() {
        let today = timed(finished(with_model(1, "a")), (0, 0.0), (100, 1000.0));
        let mut old = timed(finished(with_model(2, "a")), (0, 0.0), (900, 1000.0));
        old.time = "17.10. 09:00:27".into();
        let models = speed_by_model(&[today, old]);
        assert_eq!(models[0].requests, 1);
        assert_eq!(models[0].generation_tok_s, Some(100.0));
    }
}
