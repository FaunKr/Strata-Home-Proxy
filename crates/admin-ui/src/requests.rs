//! The tab "Requests" of the Strata area: the request log, live from the
//! proxy, newest first, with the averages per model and two speed charts
//! above it. A key filter picks the rows all of them cover. On a narrow
//! screen each row shows the essentials and opens on tap.

use leptos::prelude::*;

#[cfg(feature = "hydrate")]
use crate::api::RequestLogMessage;
use crate::api::{
    RequestAnswer, RequestApi, RequestOutcome, RequestRefusal, RequestRow, RequestStart,
    RequestState,
};
use crate::energy::{request_energy_text, wh_text};
use crate::request_stats::{ChartPoint, ModelAverages, filtered, keys, request_stats, ticks};

/// Finished rows the tab keeps, like the proxy's `LIMIT`.
#[cfg(feature = "hydrate")]
const KEPT: usize = 1000;

#[component]
pub fn RequestsTab() -> impl IntoView {
    let rows = RwSignal::new(Vec::<RequestRow>::new());
    let loaded = RwSignal::new(false);
    let lost = RwSignal::new(false);
    // The rows opened on a narrow screen, by id.
    let open = RwSignal::new(Vec::<u64>::new());
    #[cfg(feature = "hydrate")]
    crate::stream::follow(
        "/admin/api/requests-stream",
        move |text| {
            if let Ok(message) = serde_json::from_str::<RequestLogMessage>(&text) {
                rows.update(|r| apply(r, message));
                loaded.set(true);
            }
        },
        lost,
    );
    // The key whose rows the tab shows; all of them for `None`.
    let key = RwSignal::new(None::<String>);
    let key_names = Memo::new(move |_| rows.with(|r| keys(r)));
    // The chosen key while it is in the log; once its last row is gone,
    // all keys again, as the filter shows.
    let chosen = Memo::new(move |_| key.get().filter(|k| key_names.with(|n| n.contains(k))));
    let shown = Memo::new(move |_| {
        chosen.with(|k| rows.with(|r| filtered(r, k.as_deref()).cloned().collect::<Vec<_>>()))
    });
    let stats = Memo::new(move |_| chosen.with(|k| rows.with(|r| request_stats(r, k.as_deref()))));
    view! {
        <div class="page-head">
            <h1>"Requests"</h1>
        </div>
        <section class="card">
            <div class="card-head">
                <h2>"Speeds by model"</h2>
                <div class="key-filter">
                    <label for="request-key">"Key"</label>
                    <select
                        id="request-key"
                        on:change=move |ev| {
                            let value = event_target_value(&ev);
                            key.set((!value.is_empty()).then_some(value));
                        }
                    >
                        <option value="" selected=move || chosen.with(Option::is_none)>
                            "All keys"
                        </option>
                        {move || {
                            key_names
                                .get()
                                .into_iter()
                                .map(|name| {
                                    let option_name = name.clone();
                                    let value = name.clone();
                                    view! {
                                        <option
                                            value=value
                                            selected=move || {
                                                chosen.with(|k| k.as_deref() == Some(option_name.as_str()))
                                            }
                                        >
                                            {name}
                                        </option>
                                    }
                                })
                                .collect::<Vec<_>>()
                        }}
                    </select>
                </div>
            </div>
            <p class="muted small">
                "Over the requests in the log below. A speed is the tokens of all requests over their time together."
            </p>
            {move || {
                let stats = stats.get();
                if !loaded.get() {
                    view! { <p class="muted">"Loading…"</p> }.into_any()
                } else if shown.with(Vec::is_empty) {
                    view! { <p class="muted">"No requests yet."</p> }.into_any()
                } else if stats.models.is_empty() {
                    view! { <p class="muted">"No speeds yet."</p> }.into_any()
                } else {
                    view! {
                        <Averages models=stats.models.clone() />
                        <Legend models=stats.models />
                        <div class="charts">
                            <SpeedChart
                                caption="Generation tok/s over time"
                                points=stats.over_time
                                axis=XAxis::Time
                            />
                            <SpeedChart
                                caption="Generation tok/s by prompt tokens"
                                points=stats.by_prompt
                                axis=XAxis::Tokens
                            />
                        </div>
                    }
                        .into_any()
                }
            }}
        </section>
        <section class="card">
            <div class="card-head">
                <h2>"Request log"</h2>
                {move || {
                    let (text, class) = if lost.get() {
                        ("Reconnecting", "badge is-warn")
                    } else {
                        ("Live", "badge is-ok")
                    };
                    view! {
                        <span class=class>
                            <span class="dot"></span>
                            {text}
                        </span>
                    }
                }}
            </div>
            <p class="muted small">
                "Each request through the proxy that made the model work, newest first. Only numbers, never the text."
            </p>
            {move || {
                if !loaded.get() {
                    view! { <p class="muted">"Loading…"</p> }.into_any()
                } else if shown.with(Vec::is_empty) {
                    view! { <p class="muted">"No requests yet."</p> }.into_any()
                } else {
                    view! { <RequestTable rows=shown open /> }.into_any()
                }
            }}
        </section>
    }
}

/// The class that gives a swatch or dot its model's color.
fn series(color: usize) -> String {
    format!("series series-{color}")
}

#[component]
fn Averages(models: Vec<ModelAverages>) -> impl IntoView {
    view! {
        <div class="averages">
            <table>
                <thead>
                    <tr>
                        <th scope="col">"Model"</th>
                        <th scope="col" class="num">"Requests"</th>
                        <th scope="col" class="num">"Prefill tok/s"</th>
                        <th scope="col" class="num">"Gen. tok/s"</th>
                        <th scope="col" class="num">"First token"</th>
                    </tr>
                </thead>
                <tbody>
                    {models
                        .into_iter()
                        .map(|m| {
                            view! {
                                <tr>
                                    <td class="model">
                                        <span class=format!("swatch {}", series(m.color))></span>
                                        {m.model}
                                    </td>
                                    <td class="num">{m.requests}</td>
                                    <td class="num">{rate(m.prefill_tok_s)}</td>
                                    <td class="num">{rate(m.generation_tok_s)}</td>
                                    <td class="num">
                                        {millis(m.first_token_ms.map(|ms| ms.round() as u64))}
                                    </td>
                                </tr>
                            }
                        })
                        .collect::<Vec<_>>()}
                </tbody>
            </table>
        </div>
    }
}

/// Which model each color in the charts is.
#[component]
fn Legend(models: Vec<ModelAverages>) -> impl IntoView {
    view! {
        <ul class="legend">
            {models
                .into_iter()
                .map(|m| {
                    view! {
                        <li>
                            <span class=format!("swatch {}", series(m.color))></span>
                            {m.model}
                        </li>
                    }
                })
                .collect::<Vec<_>>()}
        </ul>
    }
}

#[derive(Clone, Copy, PartialEq)]
enum XAxis {
    /// Arrival times, labelled at both ends.
    Time,
    /// Prompt tokens from 0, with round ticks.
    Tokens,
}

// The chart's drawing area, in the units of its `viewBox`.
const WIDTH: f64 = 400.0;
const HEIGHT: f64 = 220.0;
const LEFT: f64 = 40.0;
const RIGHT: f64 = 12.0;
const TOP: f64 = 10.0;
const BOTTOM: f64 = 26.0;

/// One dot per request: generation tok/s up, `axis` across.
#[component]
fn SpeedChart(caption: &'static str, points: Vec<ChartPoint>, axis: XAxis) -> impl IntoView {
    if points.is_empty() {
        return view! {
            <figure class="chart">
                <figcaption>{caption}</figcaption>
                <p class="muted">"No speeds yet."</p>
            </figure>
        }
        .into_any();
    }
    let y_ticks = ticks(points.iter().map(|p| p.y).fold(0.0, f64::max), 4);
    let y_top = y_ticks.last().copied().unwrap_or(1.0);
    let lowest = points.iter().min_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
    let highest = points.iter().max_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
    let (x_from, x_to, x_labels) = match axis {
        XAxis::Time if lowest.x == highest.x => (
            lowest.x - 1.0,
            lowest.x + 1.0,
            vec![(lowest.x, lowest.x_text.clone())],
        ),
        XAxis::Time => (
            lowest.x,
            highest.x,
            vec![
                (lowest.x, lowest.x_text.clone()),
                (highest.x, highest.x_text.clone()),
            ],
        ),
        XAxis::Tokens => {
            let t = ticks(highest.x, 4);
            let top = t.last().copied().unwrap_or(1.0);
            (
                0.0,
                top,
                t.into_iter().map(|v| (v, tokens_text(v))).collect(),
            )
        }
    };
    let plot_w = WIDTH - LEFT - RIGHT;
    let plot_h = HEIGHT - TOP - BOTTOM;
    let x_at = move |x: f64| LEFT + (x - x_from) / (x_to - x_from) * plot_w;
    let y_at = move |y: f64| TOP + plot_h - y / y_top * plot_h;
    let label_count = x_labels.len();
    view! {
        <figure class="chart">
            <figcaption>{caption}</figcaption>
            <svg viewBox=format!("0 0 {WIDTH} {HEIGHT}") role="img" aria-label=caption>
                {y_ticks
                    .iter()
                    .map(|&v| {
                        let y = y_at(v);
                        view! {
                            <line class="grid" x1=LEFT x2=WIDTH - RIGHT y1=y y2=y />
                            <text class="tick" x=LEFT - 6.0 y=y + 4.0 text-anchor="end">
                                {number_text(v)}
                            </text>
                        }
                    })
                    .collect::<Vec<_>>()}
                {x_labels
                    .into_iter()
                    .enumerate()
                    .map(|(i, (v, text))| {
                        // The time labels sit inside the chart's ends.
                        let anchor = match axis {
                            XAxis::Time if label_count > 1 && i == 0 => "start",
                            XAxis::Time if label_count > 1 => "end",
                            _ => "middle",
                        };
                        view! {
                            <text class="tick" x=x_at(v) y=HEIGHT - 8.0 text-anchor=anchor>
                                {text}
                            </text>
                        }
                    })
                    .collect::<Vec<_>>()}
                {points
                    .into_iter()
                    .map(|p| {
                        view! {
                            <circle
                                class=format!("dot {}", series(p.color))
                                cx=x_at(p.x)
                                cy=y_at(p.y)
                                r="4"
                            >
                                <title>{p.title()}</title>
                            </circle>
                        }
                    })
                    .collect::<Vec<_>>()}
            </svg>
        </figure>
    }
    .into_any()
}

/// A tick on the speed axis: whole numbers where they are round.
fn number_text(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

/// A tick on the prompt axis: "2.5k" for 2500.
fn tokens_text(v: f64) -> String {
    if v >= 1000.0 {
        format!("{}k", number_text(v / 1000.0))
    } else {
        number_text(v)
    }
}

#[component]
fn RequestTable(rows: Memo<Vec<RequestRow>>, open: RwSignal<Vec<u64>>) -> impl IntoView {
    // At 1280 px these columns fill the table: one more made CI's ui-check
    // fail ("table scrolls sideways") while the session's run passed, its
    // numbers being shorter. A new value goes under a column (`sub`) or
    // into the details.
    view! {
        <div class="request-table">
            <table>
                <thead>
                    <tr>
                        <th scope="col">"Time"</th>
                        <th scope="col">"Key"</th>
                        <th scope="col" class="wide">"Model"</th>
                        <th scope="col" class="wide">"API"</th>
                        <th scope="col">"Type"</th>
                        <th scope="col" class="wide num">"Prompt"</th>
                        <th scope="col" class="wide num">"Thinking"</th>
                        <th scope="col" class="num">"Output"</th>
                        <th scope="col" class="wide num">"Prefill tok/s"</th>
                        <th scope="col" class="num">"Gen. tok/s"</th>
                        <th scope="col" class="wide num">"First token"</th>
                        <th scope="col" class="wide num">"Duration"</th>
                        <th scope="col" class="wide num">"Wait"</th>
                        <th scope="col" class="wide">"Status"</th>
                    </tr>
                </thead>
                <For
                    each=move || rows.get()
                    key=|row| (row.id, row.state, row.duration_ms, row.outcome)
                    children=move |row| view! { <RequestLine row open /> }
                />
            </table>
        </div>
    }
}

/// One request: its row, and the details a narrow screen shows on tap.
#[component]
fn RequestLine(row: RequestRow, open: RwSignal<Vec<u64>>) -> impl IntoView {
    let id = row.id;
    let is_open = move || open.with(|o| o.contains(&id));
    let toggle = move |_| {
        open.update(|o| match o.iter().position(|&x| x == id) {
            Some(i) => {
                o.remove(i);
            }
            None => o.push(id),
        })
    };
    let model = row.model.clone().unwrap_or_else(|| "–".into());
    let details = [
        ("Model", model.clone()),
        ("API", api_label(row.api).to_string()),
        ("Prompt", prompt_text(&row)),
        ("Thinking", thinking_text(&row)),
        ("Prefill", speed(row.prefill_tok_s())),
        ("First token", millis(row.first_token_ms)),
        ("Duration", duration(&row)),
        ("Wait", wait(&row)),
        ("Energy", request_energy_text(&row)),
        ("Status", status_text(&row)),
    ];
    let unusual = !is_done(&row);
    view! {
        <tbody class="request" class:open=is_open>
            <tr on:click=toggle>
                <td>{row.time.clone()}</td>
                <td>{row.key.clone()}</td>
                <td class="wide model">{model}</td>
                <td class="wide">{api_label(row.api)}</td>
                <td class="type">
                    {type_label(&row)}
                    {unusual
                        .then(|| {
                            view! {
                                <span class="sub narrow" class:bad=is_bad(&row)>
                                    {status_text(&row)}
                                </span>
                            }
                        })}
                </td>
                <td class="wide num">
                    {count(row.prompt_tokens)}
                    {row
                        .cached_tokens
                        .filter(|&c| c > 0)
                        .map(|c| view! { <span class="sub">{format!("{c} cached")}</span> })}
                </td>
                <td class="wide num">{thinking_text(&row)}</td>
                <td class="num">{count(row.output_tokens)}</td>
                <td class="wide num">{rate(row.prefill_tok_s())}</td>
                <td class="num">{rate(row.generation_tok_s())}</td>
                <td class="wide num">{millis(row.first_token_ms)}</td>
                <td class="wide num">
                    {duration(&row)}
                    // The request energy under the time it took; with € on tap.
                    {row.energy_wh.map(|wh| view! { <span class="sub">{wh_text(wh)}</span> })}
                </td>
                <td class="wide num">{wait(&row)}</td>
                <td class="wide status" class:bad=is_bad(&row)>
                    {status_text(&row)}
                </td>
            </tr>
            <tr class="request-more">
                <td colspan="14">
                    <dl>
                        {details
                            .into_iter()
                            .map(|(term, value)| view! {
                                <dt>{term}</dt>
                                <dd>{value}</dd>
                            })
                            .collect::<Vec<_>>()}
                    </dl>
                </td>
            </tr>
        </tbody>
    }
}

/// Takes a message of the stream into the rows, newest first. Shared with
/// the overview's deck, which follows the same stream for its live cells.
#[cfg(feature = "hydrate")]
pub(crate) fn apply(rows: &mut Vec<RequestRow>, message: RequestLogMessage) {
    match message {
        RequestLogMessage::All { rows: all } => *rows = all,
        RequestLogMessage::Row { row } => {
            match rows.iter().position(|r| r.id == row.id) {
                Some(i) => rows[i] = *row,
                None => {
                    let at = rows
                        .iter()
                        .position(|r| r.id < row.id)
                        .unwrap_or(rows.len());
                    rows.insert(at, *row);
                }
            }
            // Running rows on top of the finished ones the proxy keeps.
            let mut finished = 0;
            rows.retain(|r| {
                finished += usize::from(r.state == RequestState::Finished);
                r.state != RequestState::Finished || finished <= KEPT
            });
        }
    }
}

fn api_label(api: RequestApi) -> &'static str {
    match api {
        RequestApi::Chat => "chat",
        RequestApi::Messages => "messages",
        RequestApi::Responses => "responses",
        RequestApi::Completions => "completions",
        RequestApi::Embeddings => "embeddings",
        RequestApi::Images => "images",
    }
}

/// "prompt → tool call", or the part that is known; the kind of request
/// for the APIs that have no turns.
pub fn type_label(row: &RequestRow) -> String {
    match row.api {
        RequestApi::Completions => return "completion".into(),
        RequestApi::Embeddings => return "embedding".into(),
        RequestApi::Images => return "image".into(),
        RequestApi::Chat | RequestApi::Messages | RequestApi::Responses => {}
    }
    let start = row.start.map(|s| match s {
        RequestStart::Prompt => "prompt",
        RequestStart::ToolResult => "tool result",
        RequestStart::Continue => "continue",
    });
    let answer = row.answer.map(|a| match a {
        RequestAnswer::Text => "text",
        RequestAnswer::ToolCall => "tool call",
    });
    match (start, answer) {
        (Some(s), Some(a)) => format!("{s} → {a}"),
        (Some(x), None) | (None, Some(x)) => x.to_string(),
        (None, None) => "–".into(),
    }
}

fn prompt_text(row: &RequestRow) -> String {
    match (row.prompt_tokens, row.cached_tokens) {
        (Some(p), Some(c)) if c > 0 => format!("{p} ({c} cached)"),
        (p, _) => count(p),
    }
}

/// "≈" marks the proxy's estimate.
fn thinking_text(row: &RequestRow) -> String {
    match row.thinking_tokens {
        Some(n) if row.thinking_estimated => format!("≈ {n}"),
        n => count(n),
    }
}

fn count(n: Option<u64>) -> String {
    n.map_or_else(|| "–".into(), |n| n.to_string())
}

/// A speed in a column whose head names the unit.
fn rate(tok_s: Option<f64>) -> String {
    tok_s.map_or_else(|| "–".into(), |v| format!("{v:.1}"))
}

fn speed(tok_s: Option<f64>) -> String {
    tok_s.map_or_else(|| "–".into(), |v| format!("{v:.1} tok/s"))
}

fn millis(ms: Option<u64>) -> String {
    match ms {
        None => "–".into(),
        Some(ms) if ms < 1000 => format!("{ms} ms"),
        Some(ms) if ms < 60_000 => format!("{:.1} s", ms as f64 / 1000.0),
        Some(ms) => format!("{} min {} s", ms / 60_000, ms % 60_000 / 1000),
    }
}

/// Finished as asked.
fn is_done(row: &RequestRow) -> bool {
    row.state == RequestState::Finished && row.outcome == RequestOutcome::Done
}

/// Finished without a whole answer.
fn is_bad(row: &RequestRow) -> bool {
    row.state == RequestState::Finished && row.outcome != RequestOutcome::Done
}

/// None until the request is finished.
fn duration(row: &RequestRow) -> String {
    match row.state {
        RequestState::Finished => millis(Some(row.duration_ms)),
        _ => "–".into(),
    }
}

/// None while the request waits for the PC.
fn wait(row: &RequestRow) -> String {
    match row.state {
        RequestState::WakingPc => "–".into(),
        _ => millis(Some(row.wait_ms)),
    }
}

/// The state of a request on its way, else its outcome.
fn status_text(row: &RequestRow) -> String {
    match row.state {
        RequestState::WakingPc => "waking PC".into(),
        RequestState::Running => "running".into(),
        RequestState::Finished => outcome_text(row.outcome),
    }
}

fn outcome_text(outcome: RequestOutcome) -> String {
    match outcome {
        RequestOutcome::Done => "done".into(),
        RequestOutcome::CutOff => "cut off at max tokens".into(),
        RequestOutcome::StrataError { status } => format!("Strata error {status}"),
        RequestOutcome::NoAnswer => "no answer from Strata".into(),
        RequestOutcome::Lost => "lost".into(),
        RequestOutcome::CancelledByClient => "cancelled by client".into(),
        RequestOutcome::Refused { reason } => format!(
            "refused: {}",
            match reason {
                RequestRefusal::Gaming => "gaming mode",
                RequestRefusal::Tuning => "tune running",
                RequestRefusal::WakeTimeout => "PC did not wake in time",
                RequestRefusal::NoMac => "PC cannot be woken",
                RequestRefusal::NotSetUp => "Strata not set up",
                RequestRefusal::TooLarge => "request too large",
                RequestRefusal::BrokenBody => "body arrived broken",
            }
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apis_without_turns_are_named_by_their_kind() {
        let row = |api| RequestRow {
            api,
            start: Some(RequestStart::Prompt),
            ..RequestRow::default()
        };
        assert_eq!(type_label(&row(RequestApi::Images)), "image");
        assert_eq!(type_label(&row(RequestApi::Embeddings)), "embedding");
        assert_eq!(type_label(&row(RequestApi::Completions)), "completion");
        assert_eq!(type_label(&row(RequestApi::Messages)), "prompt");
    }

    #[test]
    fn an_estimated_thinking_count_is_marked() {
        let row = |thinking_tokens, thinking_estimated| RequestRow {
            thinking_tokens,
            thinking_estimated,
            ..RequestRow::default()
        };
        assert_eq!(thinking_text(&row(Some(12), true)), "≈ 12");
        assert_eq!(thinking_text(&row(Some(12), false)), "12");
        assert_eq!(thinking_text(&row(None, false)), "–");
    }

    #[test]
    fn a_request_on_its_way_shows_its_state_not_an_outcome() {
        let row = |state, outcome| RequestRow {
            state,
            outcome,
            duration_ms: 1500,
            ..RequestRow::default()
        };
        let waking = row(RequestState::WakingPc, RequestOutcome::Done);
        assert_eq!(status_text(&waking), "waking PC");
        assert_eq!(duration(&waking), "–");
        assert_eq!(wait(&waking), "–");
        assert!(!is_done(&waking) && !is_bad(&waking));
        let running = row(RequestState::Running, RequestOutcome::Done);
        assert_eq!(status_text(&running), "running");
        let refused = row(
            RequestState::Finished,
            RequestOutcome::Refused {
                reason: RequestRefusal::Gaming,
            },
        );
        assert_eq!(status_text(&refused), "refused: gaming mode");
        assert_eq!(duration(&refused), "1.5 s");
        assert!(is_bad(&refused));
    }
}
