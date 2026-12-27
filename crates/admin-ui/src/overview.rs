//! The overview: the PC's state with its main button, gaming mode and keep
//! awake, tiles for Strata, requests, sleep and the PC service, the latest
//! events, and a checklist while the proxy is not fully set up.

use leptos::prelude::*;

use crate::{
    api::{
        CancelRestart, ForceSleep, HardwareView, KeepAwake, KeepAwakeChoice, Overview, PcServiceView,
        PcView, PlanRestart, PlannedUpdateView, PowerView, RequestRow, RequestState, RestartView,
        SetGaming, Setup, SleepAnswer, SleepNow, SleepView, StrataView, Wake, error_text,
        get_setup,
    },
    confirm::{Confirm, Question},
    hardware::HardwareCard,
    history::WeekCard,
    icons::Icon,
    labels::{
        NEEDS_RESTART_SERVICE, event_class, event_label, pc_badge, strata_badge, strata_job_label,
    },
};

#[cfg(feature = "hydrate")]
use crate::api::RequestLogMessage;

/// The buttons' actions; made once per page, so a result stays visible
/// while updates come in.
#[derive(Clone, Copy)]
struct Actions {
    wake: ServerAction<Wake>,
    sleep: ServerAction<SleepNow>,
    force_sleep: ServerAction<ForceSleep>,
    gaming: ServerAction<SetGaming>,
    keep: ServerAction<KeepAwake>,
    plan_restart: ServerAction<PlanRestart>,
    cancel_restart: ServerAction<CancelRestart>,
    /// The keep-awake choice pressed last, to mark it while it lasts.
    picked: RwSignal<Option<KeepAwakeChoice>>,
}

/// The latest overview, and seconds counted since it arrived.
#[derive(Clone, Copy)]
pub(crate) struct Live {
    pub overview: RwSignal<Option<Overview>>,
    since: RwSignal<u64>,
    pub lost: RwSignal<bool>,
}

impl Live {
    /// Follows the overview stream while the page that calls it is shown.
    pub fn follow() -> Self {
        let live = Self {
            overview: RwSignal::new(None),
            since: RwSignal::new(0),
            lost: RwSignal::new(false),
        };
        #[cfg(feature = "hydrate")]
        client::connect(live);
        live
    }

    /// The proxy's clock now (Unix seconds), counted on from the latest
    /// overview; `None` until one arrived.
    pub fn now(&self) -> Option<u64> {
        let since = self.since.get();
        self.overview.with(|o| o.as_ref().map(|o| o.now + since))
    }
}

#[component]
pub fn OverviewPage() -> impl IntoView {
    let live = expect_context::<Live>();
    // The newest request-log rows, for the deck's speed and live cells: the
    // same stream the Requests page follows, opened a second time here.
    let rows = RwSignal::new(Vec::<RequestRow>::new());
    let rows_lost = RwSignal::new(false);
    #[cfg(feature = "hydrate")]
    crate::stream::follow(
        "/admin/api/requests-stream",
        move |text| {
            if let Ok(message) = serde_json::from_str::<RequestLogMessage>(&text) {
                rows.update(|r| crate::requests::apply(r, message));
            }
        },
        rows_lost,
    );
    let actions = Actions {
        wake: ServerAction::new(),
        sleep: ServerAction::new(),
        force_sleep: ServerAction::new(),
        gaming: ServerAction::new(),
        keep: ServerAction::new(),
        plan_restart: ServerAction::new(),
        cancel_restart: ServerAction::new(),
        picked: RwSignal::new(None),
    };
    view! {
        <div class="page-head">
            <h1>"Overview"</h1>
        </div>
        <Checklist live />
        {move || match live.overview.get() {
            None if live.lost.get() => {
                view! {
                    <p class="warning" role="status">
                        "Connection to the proxy lost, reconnecting …"
                    </p>
                }
                    .into_any()
            }
            None => view! { <p class="hint">"Loading …"</p> }.into_any(),
            Some(o) => view! { <Body overview=o live actions rows rows_lost /> }.into_any(),
        }}
    }
}

/// "Finish setup", until everything is done. Before the live stream
/// arrives it shows what the server knew when the page was drawn.
#[component]
fn Checklist(live: Live) -> impl IntoView {
    let first = OnceResource::new(get_setup());
    view! {
        <Transition>
            {move || Suspend::new(async move {
                let first = first.await.ok();
                move || {
                    live.overview
                        .with(|o| o.as_ref().map(|o| o.setup))
                        .or(first)
                        .filter(|s| !s.complete())
                        .map(|setup| view! { <SetupCard setup /> })
                }
            })}
        </Transition>
    }
}

#[component]
fn SetupCard(setup: Setup) -> impl IntoView {
    let items = [
        (
            "Strata address",
            setup.configured,
            "Set address",
            "/admin#connection",
        ),
        (
            "MAC address of the PC",
            setup.mac_known,
            "Set MAC",
            "/admin#pc",
        ),
        ("PC service", setup.agent_configured, "Install", "/admin#pc"),
        (
            "API key for your clients",
            setup.api_key_exists,
            "Create key",
            "/admin#access",
        ),
        (
            "Keep changes across restarts (DATA_DIR)",
            setup.persistent,
            "How to",
            "/admin#system",
        ),
    ];
    let done = items.iter().filter(|i| i.1).count();
    let total = items.len();
    view! {
        <section class="card checklist" aria-labelledby="setup-heading">
            <div class="card-head">
                <h2 id="setup-heading">"Finish setup"</h2>
                <span class="muted small">{format!("{done} of {total} done")}</span>
            </div>
            <progress value=done max=total aria-hidden="true"></progress>
            <ul>
                {items
                    .into_iter()
                    .map(|(label, done, action, href)| {
                        view! {
                            <li class=if done { "check done" } else { "check todo" }>
                                <span class="tick">
                                    {done.then(|| view! { <Icon icon=Icon::Check size=14 /> })}
                                </span>
                                <span class="label">
                                    {label}
                                    <span class="visually-hidden">
                                        {if done { " (done)" } else { " (open)" }}
                                    </span>
                                </span>
                                {(!done).then(|| view! { <a href=href>{action}</a> })}
                            </li>
                        }
                    })
                    .collect_view()}
            </ul>
        </section>
    }
}

#[component]
fn Body(
    overview: Overview,
    live: Live,
    actions: Actions,
    rows: RwSignal<Vec<RequestRow>>,
    rows_lost: RwSignal<bool>,
) -> impl IntoView {
    let lost = move || {
        live.lost.get().then(|| {
            view! {
                <p class="warning" role="status">
                    "Connection lost, the display may be out of date."
                </p>
            }
        })
    };
    let job = overview.strata_job.clone().map(|j| {
        let percent = j.percent.map(|p| format!(", {p} %")).unwrap_or_default();
        view! {
            <p class="warning" role="status">
                {format!("Strata job running: {}{percent}. ", strata_job_label(j.kind))}
                <a href="/admin#models">"View"</a>
            </p>
        }
    });
    let events = overview.events.clone();
    let hardware = (overview.setup.agent_configured || overview.power != PowerView::NotConfigured)
        .then(|| {
            let hardware = overview
                .setup
                .agent_configured
                .then(|| overview.hardware.clone());
            view! { <HardwareCard hardware pc=overview.pc power=overview.power.clone() /> }
        });
    view! {
        {lost}
        {job}
        <Deck overview=overview.clone() live rows rows_lost />
        <Hero overview=overview.clone() actions />
        <div class="quick">
            <GamingCard overview=overview.clone() actions />
            <KeepAwakeCard overview=overview.clone() actions />
        </div>
        <Tiles overview=overview.clone() live />
        <WeekCard week=overview.week.clone() />
        {hardware}
        <section class="card" aria-labelledby="events-heading">
            <h2 id="events-heading">"Recent events"</h2>
            {if events.is_empty() {
                view! { <p class="hint">"None yet."</p> }.into_any()
            } else {
                view! {
                    <ul class="events">
                        {events
                            .into_iter()
                            .map(|e| {
                                view! {
                                    <li>
                                        <span class="time">{e.time}</span>
                                        <span class=format!("ev-dot {}", event_class(e.kind))></span>
                                        <span>
                                            {event_label(e.kind)}
                                            {e
                                                .detail
                                                .map(|d| {
                                                    view! { <span class="hint">{format!(" · {d}")}</span> }
                                                })}
                                        </span>
                                    </li>
                                }
                            })
                            .collect_view()}
                    </ul>
                }
                    .into_any()
            }}
        </section>
    }
}

/// One cell of the deck: a label with its light, a value, and a sub-line.
#[component]
fn DCell(
    label: &'static str,
    led: &'static str,
    value: String,
    unit: Option<&'static str>,
    sub: String,
) -> impl IntoView {
    let led_class = if led.is_empty() {
        "led".to_string()
    } else {
        format!("led {led}")
    };
    view! {
        <div class="dcell">
            <span class="dl">
                <span class=led_class aria-hidden="true"></span>
                {label}
            </span>
            <span class="dv">
                {value}
                {unit.map(|u| view! { <small>{u}</small> })}
            </span>
            <span class="ds">{sub}</span>
        </div>
    }
}

/// The deck band: the PC's state and Strata, the live speed, the power
/// draw, the temperature, today's and the week's energy, and the newest
/// request — eight facts in one violet band, the first thing the eye lands
/// on. The speed and the live cells follow the request log, like the
/// Requests page does.
#[component]
fn Deck(
    overview: Overview,
    live: Live,
    rows: RwSignal<Vec<RequestRow>>,
    rows_lost: RwSignal<bool>,
) -> impl IntoView {
    move || {
        let now = live.now().unwrap_or(overview.now);
        // The newest request, cloned out of the log so the once-a-second
        // tick copies no more than this band needs.
        let latest = rows.with(|r| r.first().cloned());
        let finished = latest.as_ref().filter(|r| r.state == RequestState::Finished);
        let row_gen = finished.and_then(|r| r.generation_tok_s());
        let row_prefill = finished.and_then(|r| r.prefill_tok_s());

        // Power: the PC's state, and when it goes to sleep next.
        let power_value = match overview.pc {
            PcView::Unknown => "unknown",
            PcView::Asleep => "asleep",
            PcView::Waking => "waking",
            PcView::Awake => "awake",
            PcView::Gaming => "gaming",
        };
        let power_led = match overview.pc {
            PcView::Awake | PcView::Gaming => "g",
            PcView::Waking => "b",
            _ => "",
        };
        let power_sub = match &overview.sleep {
            SleepView::At(at) => {
                let left = at.saturating_sub(now);
                if left < 60 {
                    "sleeps in under a minute".to_string()
                } else {
                    format!("sleeps in {} min", left / 60)
                }
            }
            SleepView::Asleep => "wakes on request".to_string(),
            SleepView::Waking => "waking …".to_string(),
            SleepView::Gaming => "gaming mode keeps it awake".to_string(),
            SleepView::KeptAwake { until } => format!("kept awake until {until}"),
            SleepView::Busy => "working on requests".to_string(),
            SleepView::Refused { reason, .. } => format!("sleep refused: {reason}"),
            SleepView::NoAgent => "no PC service: sleeps never asked".to_string(),
            SleepView::Unknown => "state unknown".to_string(),
        };

        // Speed: live while Strata works, else the newest finished request.
        let (gen_speed, prefill, speed_led) = match &overview.strata {
            StrataView::Busy {
                tokens_per_sec, ..
            } => (*tokens_per_sec, row_prefill, "b"),
            _ => (row_gen, row_prefill, ""),
        };
        let gen_text = gen_speed
            .map(|g| format!("{g:.1}"))
            .unwrap_or_else(|| "—".into());
        let prefill_text = prefill
            .map(|p| format!("{p:.0}"))
            .unwrap_or_else(|| "—".into());
        let speed_sub = if gen_speed.is_some() || prefill.is_some() {
            "gen · prefill (prompt)".to_string()
        } else {
            "no finished request yet".to_string()
        };
        let speed_led_class = if speed_led.is_empty() {
            "led".to_string()
        } else {
            format!("led {speed_led}")
        };

        // Strata: its state as the badge names it, and what that means.
        let (strata_value, _) = strata_badge(&overview);
        let strata_led = match overview.strata {
            StrataView::Unloaded | StrataView::Ready => "g",
            StrataView::Busy { .. } => "b",
            _ => "",
        };
        let strata_sub = strata_sentence(&overview.strata);

        // The draw at the wall.
        let (draw_value, draw_sub) = match &overview.power {
            PowerView::Watts(w) => (format!("{w:.0} W"), "wall plug".to_string()),
            PowerView::NotConfigured => ("—".to_string(), "no power plug".to_string()),
            PowerView::Unreachable => ("—".to_string(), "plug not answering".to_string()),
        };

        // The GPU's temperature; the CPU reports none, so its load beside.
        let (temp_value, temp_unit, temp_sub) = match &overview.hardware {
            HardwareView::Values(hw) => match hw.gpu.as_ref().and_then(|g| g.temp_c) {
                Some(t) => {
                    let cpu = hw
                        .cpu
                        .load_pct
                        .map(|l| format!(" · CPU load {:.0}%", l))
                        .unwrap_or_default();
                    (
                        format!("{t:.0}"),
                        Some("°C"),
                        format!("GPU{cpu}"),
                    )
                }
                None => ("—".to_string(), None, "no GPU reading".to_string()),
            },
            HardwareView::Unavailable => ("—".to_string(), None, "no readings".to_string()),
            HardwareView::Unsupported => ("—".to_string(), None, "PC service too old".into()),
        };

        // Today's energy, and what sleeping saved this week.
        let price = overview.week.power.price_ct_per_kwh / 100.0;
        let (today_value, today_sub) = match overview.week.days.last() {
            Some(day) => (
                format!("{:.1} kWh", day.energy.kwh),
                format!("€{:.2} at €{price:.2}/kWh", day.energy.eur),
            ),
            None => ("—".to_string(), "no energy yet".to_string()),
        };
        let saved = overview.week.totals.energy;
        let saved_value = format!("{:.1} kWh", saved.saved_kwh);
        let saved_sub = format!("€{:.2} this week", saved.saved_eur);

        // The newest request: who sent it, how long ago, how fast.
        let (live_value, live_sub, live_led) = match &latest {
            Some(row) => {
                let ago = now.saturating_sub(row.at);
                let ago_text = if ago < 60 {
                    format!("{ago} s ago")
                } else {
                    format!("{} ago", idle_text(ago))
                };
                let speed = row
                    .generation_tok_s()
                    .map(|s| format!("{s:.1} tok/s"))
                    .unwrap_or_else(|| "no speed yet".to_string());
                (
                    row.key.clone(),
                    format!("{ago_text} · {speed}"),
                    if row.state == RequestState::Running {
                        "b"
                    } else {
                        ""
                    },
                )
            }
            None => (
                "—".to_string(),
                if rows_lost.get() {
                    "stream lost".to_string()
                } else {
                    "no requests yet".to_string()
                },
                "",
            ),
        };

        view! {
            <section class="deck v-violet" aria-label="At a glance">
                <DCell
                    label="Power"
                    led=power_led
                    value=power_value.to_string()
                    unit=None
                    sub=power_sub
                />
                <div class="dcell speed">
                    <span class="dl">
                        <span class=speed_led_class aria-hidden="true"></span>
                        "Speed"
                    </span>
                    <span class="dv">
                        {gen_text}
                        <span class="sep">"gen"</span>
                        <span class="pv">{prefill_text}</span>
                        <small>"\u{a0}tok/s"</small>
                    </span>
                    <span class="ds">{speed_sub}</span>
                </div>
                <DCell
                    label="Strata"
                    led=strata_led
                    value=strata_value.to_string()
                    unit=None
                    sub=strata_sub
                />
                <DCell label="Draw" led="" value=draw_value unit=None sub=draw_sub />
                <DCell label="Temp" led="" value=temp_value unit=temp_unit sub=temp_sub />
                <DCell label="Today" led="" value=today_value unit=None sub=today_sub />
                <DCell label="Saved" led="g" value=saved_value unit=None sub=saved_sub />
                <DCell label="Live" led=live_led value=live_value unit=None sub=live_sub />
            </section>
        }
    }
}

/// The PC's state, large, with the button that fits it.
#[component]
fn Hero(overview: Overview, actions: Actions) -> impl IntoView {
    let Actions {
        wake,
        sleep,
        force_sleep,
        plan_restart,
        cancel_restart,
        ..
    } = actions;
    let confirm = expect_context::<Confirm>();
    let pc = overview.pc;
    let (_, class) = pc_badge(pc);
    let restart = overview.restart.clone();
    let planned = overview
        .pc_service
        .as_ref()
        .map(|s| s.planned.clone())
        .unwrap_or_default();
    let (title, sub) = match &planned {
        PlannedUpdateView::Running => (
            "Updating the PC service …".to_string(),
            "The PC sleeps once the new version answers.".to_string(),
        ),
        _ => match (&restart, pc) {
        (RestartView::Restarting, _) => (
            "Restarting …".to_string(),
            "The PC restarts and comes back by itself.".to_string(),
        ),
        (RestartView::Overdue, _) => (
            "Not back yet".to_string(),
            "The PC restarted 5 minutes ago and the PC service does not answer: it may wait at the login screen, or an app holds the restart.".to_string(),
        ),
        _ => match pc {
        PcView::Asleep => (
            "Asleep".to_string(),
            "The next request wakes it automatically.".to_string(),
        ),
        PcView::Waking => (
            "Waking up …".to_string(),
            "Wake packet sent, waiting for Strata to answer.".to_string(),
        ),
        PcView::Awake => ("Awake".to_string(), strata_sentence(&overview.strata)),
        PcView::Gaming => (
            "Awake, gaming".to_string(),
            "Strata is paused while gaming mode is on.".to_string(),
        ),
        PcView::Unknown => (
            "Unknown".to_string(),
            "The proxy has not reached the PC yet.".to_string(),
        ),
        },
        },
    };
    let setup = overview.setup;
    let can_wake = setup.mac_known && setup.configured;
    let button = match pc {
        PcView::Asleep | PcView::Unknown => view! {
            <button
                type="button"
                class="hero-btn"
                disabled=move || !can_wake || wake.pending().get()
                on:click=move |_| {
                    wake.dispatch(Wake {});
                }
            >
                <Icon icon=Icon::Power size=18 />
                "Wake PC"
            </button>
        }
        .into_any(),
        PcView::Waking => view! {
            <button type="button" class="hero-btn" disabled>
                "Waking …"
            </button>
        }
        .into_any(),
        PcView::Awake => {
            let agent = setup.agent_configured;
            view! {
                <button
                    type="button"
                    class="secondary hero-btn"
                    disabled=move || !agent || sleep.pending().get()
                    on:click=move |_| {
                        sleep.dispatch(SleepNow {});
                    }
                >
                    <Icon icon=Icon::Moon size=18 />
                    "Sleep now"
                </button>
            }
            .into_any()
        }
        PcView::Gaming => {
            let agent = setup.agent_configured;
            view! {
                <button
                    type="button"
                    class="secondary hero-btn"
                    disabled=move || !agent || force_sleep.pending().get()
                    on:click=move |_| ask_force_sleep(confirm, force_sleep, "Gaming mode is on")
                >
                    <Icon icon=Icon::Moon size=18 />
                    "Force sleep"
                </button>
            }
            .into_any()
        }
    };
    let icon = if pc == PcView::Asleep {
        Icon::Moon
    } else {
        Icon::Monitor
    };
    view! {
        <section class="card hero" aria-label="PC">
            <div class="hero-main">
                <div class=format!("hero-icon {class}")>
                    <Icon icon size=26 />
                </div>
                <div>
                    <p class="eyebrow">"Your PC"</p>
                    <p class="hero-state">{title}</p>
                    <p class="muted">{sub}</p>
                </div>
            </div>
            <div>{button}</div>
            {result_text(wake.value())}
            <SleepResult
                sleep
                force_sleep
                offer=pc == PcView::Awake && setup.agent_configured
            />
            <ForceSleepResult force_sleep asleep=pc == PcView::Asleep />
            <RestartControls restart agent=setup.agent_configured plan_restart cancel_restart />
            {matches!(planned, PlannedUpdateView::Planned { .. })
                .then(|| view! { <p role="status">"PC service update planned"</p> })}
        </section>
    }
}

/// The Planned restart: the button that arms it, or that it is armed with
/// *Cancel* and the last refusal.
#[component]
fn RestartControls(
    restart: RestartView,
    agent: bool,
    plan_restart: ServerAction<PlanRestart>,
    cancel_restart: ServerAction<CancelRestart>,
) -> impl IntoView {
    let controls = match restart {
        RestartView::Off => Some(
            view! {
                <button
                    type="button"
                    class="secondary"
                    disabled=move || plan_restart.pending().get()
                    on:click=move |_| {
                        plan_restart.dispatch(PlanRestart {});
                    }
                >
                    <Icon icon=Icon::Power size=16 />
                    "Restart at next sleep"
                </button>
            }
            .into_any(),
        ),
        RestartView::Unavailable if agent => Some(
            view! {
                <button type="button" class="secondary" disabled>
                    <Icon icon=Icon::Power size=16 />
                    "Restart at next sleep"
                </button>
                <p class="hint">{NEEDS_RESTART_SERVICE}</p>
            }
            .into_any(),
        ),
        RestartView::Planned { refused } => Some(
            view! {
                <div class="toggle-row">
                    <p role="status">"Restart planned"</p>
                    <button
                        type="button"
                        class="secondary"
                        disabled=move || cancel_restart.pending().get()
                        on:click=move |_| {
                            cancel_restart.dispatch(CancelRestart {});
                        }
                    >
                        "Cancel"
                    </button>
                </div>
                {refused.map(|r| view! { <p class="hint">{format!("Last try refused: {r}")}</p> })}
            }
            .into_any(),
        ),
        RestartView::Unavailable | RestartView::Restarting | RestartView::Overdue => None,
    };
    view! {
        <div class="restart">
            {controls}
            {result_text(plan_restart.value())}
            {result_text(cancel_restart.value())}
        </div>
    }
}

/// What Sleep now answered; under a refusal, Force sleep while `offer`
/// holds (the PC is awake, and the gaming state has its own button).
#[component]
fn SleepResult(
    sleep: ServerAction<SleepNow>,
    force_sleep: ServerAction<ForceSleep>,
    offer: bool,
) -> impl IntoView {
    let confirm = expect_context::<Confirm>();
    move || {
        let reason = match sleep.value().get()? {
            Ok(SleepAnswer::Accepted) => return None,
            Ok(SleepAnswer::Refused { reason }) => reason,
            Err(e) => {
                return Some(
                    view! { <p class="error" role="alert">{error_text(&e)}</p> }.into_any(),
                );
            }
        };
        let text = format!("Refused: {reason}");
        let button = offer.then(|| {
            view! {
                <button
                    type="button"
                    class="secondary"
                    disabled=move || force_sleep.pending().get()
                    on:click=move |_| ask_force_sleep(confirm, force_sleep, &reason)
                >
                    "Force sleep"
                </button>
            }
        });
        Some(
            view! {
                <div class="refusal">
                    <p class="error" role="alert">{text}</p>
                    {button}
                </div>
            }
            .into_any(),
        )
    }
}

/// What Force sleep answered: its error, or, once the PC counts as
/// asleep, that it was forced to.
#[component]
fn ForceSleepResult(force_sleep: ServerAction<ForceSleep>, asleep: bool) -> impl IntoView {
    move || match force_sleep.value().get()? {
        Ok(()) => asleep.then(|| {
            view! {
                <p class="hint" role="status">
                    "Forced to sleep; the next request wakes the PC."
                </p>
            }
            .into_any()
        }),
        Err(e) => Some(view! { <p class="error" role="alert">{error_text(&e)}</p> }.into_any()),
    }
}

/// Opens the confirm dialog for a forced sleep that overrides `reason`.
fn ask_force_sleep(confirm: Confirm, force_sleep: ServerAction<ForceSleep>, reason: &str) {
    confirm.ask(
        Question {
            title: "Force the PC to sleep?".into(),
            text: format!(
                "{reason}. The PC sleeps anyway: open requests fail, and a running Strata job is cancelled (downloaded parts are kept)."
            ),
            confirm: "Force sleep",
            danger: true,
        },
        move || {
            force_sleep.dispatch(ForceSleep {});
        },
    );
}

#[component]
fn GamingCard(overview: Overview, actions: Actions) -> impl IntoView {
    let gaming = actions.gaming;
    let busy = matches!(overview.strata, StrataView::Busy { .. });
    let agent = overview.setup.agent_configured;
    let on = overview.pc == PcView::Gaming;
    let confirm = expect_context::<Confirm>();
    view! {
        <section class="card">
            <div class="toggle-row">
                <button
                    type="button"
                    class="switch"
                    role="switch"
                    aria-checked=if on { "true" } else { "false" }
                    aria-labelledby="gaming-heading"
                    disabled=move || !agent || gaming.pending().get()
                    on:click=move |_| {
                        let enabled = !on;
                        let switch = move || {
                            gaming.dispatch(SetGaming { enabled });
                        };
                        if enabled && busy {
                            confirm
                                .ask(
                                    Question {
                                        title: "Switch on gaming mode?".into(),
                                        text: "Strata is working on a request right now. Gaming mode stops Strata, so the request fails."
                                            .into(),
                                        confirm: "Switch on",
                                        danger: false,
                                    },
                                    switch,
                                );
                        } else {
                            switch();
                        }
                    }
                >
                    <span class="knob"></span>
                </button>
                <div>
                    <h2 id="gaming-heading">"Gaming mode"</h2>
                    <p class="muted small">
                        {if agent {
                            "Pauses Strata so games get the GPU. Requests get 503 until you switch it off."
                        } else {
                            "Needs the PC service."
                        }}
                    </p>
                    {move || {
                        gaming
                            .pending()
                            .get()
                            .then(|| {
                                view! {
                                    <p class="hint" role="status">
                                        {if on { "Switching off …" } else { "Switching on …" }}
                                    </p>
                                }
                            })
                    }}
                </div>
            </div>
            {result_text(gaming.value())}
        </section>
    }
}

#[component]
fn KeepAwakeCard(overview: Overview, actions: Actions) -> impl IntoView {
    let Actions { keep, picked, .. } = actions;
    let kept = overview.keep_awake_until.clone();
    let active = kept.is_some();
    let chip = move |choice: KeepAwakeChoice, text: &'static str| {
        let pressed = move || active && picked.get() == Some(choice);
        view! {
            <button
                type="button"
                class="chip"
                aria-pressed=move || if pressed() { "true" } else { "false" }
                disabled=move || keep.pending().get()
                on:click=move |_| {
                    picked.set(Some(choice));
                    keep.dispatch(KeepAwake { choice });
                }
            >
                {text}
            </button>
        }
    };
    let text = match &kept {
        Some(until) => format!("Awake until {until}, even across a restart of the proxy."),
        None => format!(
            "Off. The PC sleeps after {} without requests.",
            idle_text(overview.idle_timeout_secs)
        ),
    };
    view! {
        <section class="card">
            <h2 id="keep-heading">"Keep awake"</h2>
            <div class="chips" role="group" aria-labelledby="keep-heading">
                {chip(KeepAwakeChoice::OneHour, "1 h")}
                {chip(KeepAwakeChoice::FourHours, "4 h")}
                {chip(KeepAwakeChoice::EightHours, "8 h")}
                {chip(KeepAwakeChoice::Morning, "Until 8:00")}
                {active.then(|| chip(KeepAwakeChoice::Off, "Stop"))}
            </div>
            <p class="muted small">{text}</p>
            {result_text(keep.value())}
        </section>
    }
}

#[component]
fn Tiles(overview: Overview, live: Live) -> impl IntoView {
    let (strata_value, _) = strata_badge(&overview);
    let strata_sub = strata_sentence(&overview.strata);
    let (last_value, last_sub) = match overview.last_request.clone() {
        Some(t) => (t, "Last API request"),
        None => ("None yet".to_string(), "Since the proxy started"),
    };
    let service = overview.pc_service.clone();
    view! {
        <div class="tiles">
            <Tile label="Strata" value=strata_value.to_string() sub=strata_sub>
                <a class="small" href="/admin/output">
                    "Output"
                </a>
            </Tile>
            <Tile label="Last request" value=last_value sub=last_sub.to_string() />
            <section class="card tile">
                <h2>"Sleep"</h2>
                <p class="tile-value">
                    <SleepText sleep=overview.sleep.clone() now=overview.now since=live.since />
                </p>
            </section>
            <ServiceTile service agent=overview.setup.agent_configured />
        </div>
    }
}

#[component]
fn Tile(
    label: &'static str,
    value: String,
    sub: String,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    view! {
        <section class="card tile">
            <h2>{label}</h2>
            <p class="tile-value">{value}</p>
            <p class="muted small">{sub}</p>
            {children.map(|c| view! { <div>{c()}</div> })}
        </section>
    }
}

#[component]
fn ServiceTile(service: Option<PcServiceView>, agent: bool) -> impl IntoView {
    let (value, sub, update) = match service {
        Some(s) => {
            let value = s
                .version
                .as_ref()
                .map_or_else(|| "Old version".to_string(), |v| format!("Version {v}"));
            let sub = if s.updating {
                "Updating …".to_string()
            } else if s.update_available {
                s.available.as_ref().map_or_else(
                    || "An update is available".to_string(),
                    |v| format!("Version {v} is available"),
                )
            } else {
                "Up to date".to_string()
            };
            (value, sub, s.update_available && !s.updating)
        }
        None if agent => (
            "Not reached yet".to_string(),
            "Reports once the PC is awake".to_string(),
            false,
        ),
        None => (
            "Not installed".to_string(),
            "No gaming mode, no automatic sleep".to_string(),
            false,
        ),
    };
    view! {
        <Tile label="PC service" value sub>
            {update.then(|| view! { <a class="small" href="/admin#pc">"Update on PC page"</a> })}
        </Tile>
    }
}

/// What Strata does, as a sentence.
pub(crate) fn strata_sentence(strata: &StrataView) -> String {
    match strata {
        StrataView::Offline => "Strata is not running.".into(),
        StrataView::Loading => "Strata is loading the model.".into(),
        StrataView::Unreachable => "Strata runs on the PC but does not answer the NAS. Check the \
                                    PC's firewall: allow Strata if Windows asked after a Strata \
                                    update, or run the install command again."
            .into(),
        StrataView::Unloaded => "Strata is ready and loads the model with the next request.".into(),
        StrataView::Ready => "Strata is ready.".into(),
        StrataView::Busy {
            processing,
            deferred,
            tokens_per_sec,
        } => {
            let mut text = match processing {
                1 => "Strata is working on 1 request".to_string(),
                n => format!("Strata is working on {n} requests"),
            };
            if let Some(waiting) = deferred.filter(|n| *n > 0) {
                text.push_str(&format!(", {waiting} waiting"));
            }
            if let Some(tps) = tokens_per_sec {
                text.push_str(&format!(", {tps:.0} tokens/s"));
            }
            text.push('.');
            text
        }
    }
}

/// `15 min`, `2 h` or `1 h 30 min`.
fn idle_text(secs: u64) -> String {
    let mins = secs.div_ceil(60);
    match (mins / 60, mins % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// `4:05` or `1:02:03`.
fn duration_text(secs: i64) -> String {
    let secs = secs.max(0);
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// The countdown, counted down in the browser between two updates.
#[component]
fn SleepText(sleep: SleepView, now: u64, since: RwSignal<u64>) -> impl IntoView {
    let left = move |at: u64| at as i64 - (now + since.get()) as i64;
    move || match &sleep {
        SleepView::At(at) => match left(*at) {
            l if l > 0 => format!("In {}", duration_text(l)),
            _ => "Now".to_string(),
        },
        SleepView::Asleep => "Asleep".into(),
        SleepView::Waking => "Waking up".into(),
        SleepView::Gaming => "Not while gaming".into(),
        SleepView::KeptAwake { until } => format!("Kept awake until {until}"),
        SleepView::Busy => "Request running".into(),
        SleepView::Refused { reason, retry_at } => {
            format!(
                "Refused: {reason}, next try in {}",
                duration_text(left(*retry_at))
            )
        }
        SleepView::NoAgent => "Never (no PC service)".into(),
        SleepView::Unknown => "PC state unknown".into(),
    }
}

fn result_text(
    value: impl Get<Value = Option<Result<(), ServerFnError>>> + Send + Sync + 'static,
) -> impl IntoView {
    move || {
        value
            .get()
            .and_then(|r| r.err())
            .map(|e| view! { <p class="error" role="alert">{error_text(&e)}</p> })
    }
}

/// The live connection in the browser.
#[cfg(feature = "hydrate")]
mod client {
    use std::time::Duration;

    use leptos::prelude::*;

    use super::{Live, Overview};

    /// Follows the overview stream while the page is shown, and counts the
    /// seconds since the last overview.
    pub fn connect(live: Live) {
        crate::stream::follow(
            "/admin/api/overview-stream",
            move |text| {
                if let Ok(overview) = serde_json::from_str::<Overview>(&text) {
                    live.overview.set(Some(overview));
                    live.since.set(0);
                }
            },
            live.lost,
        );
        let ticker = set_interval_with_handle(
            move || live.since.update(|s| *s += 1),
            Duration::from_secs(1),
        )
        .ok();
        on_cleanup(move || {
            if let Some(t) = ticker {
                t.clear();
            }
        });
    }
}
