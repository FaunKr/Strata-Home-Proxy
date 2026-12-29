//! Strata on the PC as its service reports it: the Models page, the Benchmarks
//! page with the speed and the two code benchmark cards, and the drawer's
//! groups for the version and the connection; the output lives on as its own
//! page. A job's progress comes live with the overview stream.

use std::collections::BTreeMap;

use leptos::{html::Dialog, prelude::*};
use strata_pc_protocol::{
    BenchTool, ConversationCache, ExpertProfiles, MAX_SWITCHED_CONTEXT, Pictures, STANDARD_PROFILE,
    StrataFamily, StrataInstall,
};

use crate::{
    api::{
        BenchmarkKind, CancelCodeBench, CancelStrataJob, CodeBenchModelRuns, CodeBenchRun,
        CodeBenchState, CodeBenchSuite, CodeBenchTask, CodeBenchTaskInfo, DeleteBenchmarkModel,
        DeleteBenchmarkRun, ExpertCounts, ForceRestartStrata, ForcedRestart, GenerateUpdateSummary,
        GetOptimizationPrompt, ModelEnergy, PcView, PresetState, RelayView, RunSettings,
        SamplingField, SamplingSource, SamplingSupport, SetConversationCache, SetRelay,
        SpeedModelRuns, SpeedRun, StartCodeBench, StartCodeBenchAll, StartStrataJob, StrataInfo,
        StrataJob, StrataJobKind, StrataJobState, StrataModel, StrataPage, StrataPreset,
        StrataPresets, StrataSampling, StrataSize, StrataTune, StrataUpdate, TuneMode, TuneSpeed,
        TuneUse, UpdateSummary, error_text, get_code_bench, get_strata,
    },
    confirm::{Confirm, Question},
    copy::CopyText,
    energy::TokenUnit,
    labels::{
        STRATA_CONNECTION, STRATA_DOWNLOADS, STRATA_JUDGE, STRATA_TIMEOUTS, TOO_OLD_FOR_DOWNLOADS,
        TOO_OLD_FOR_KEY, strata_badge, strata_job_label,
    },
    overview::{Live, strata_sentence},
    settings::{JudgeModels, SettingsSections},
};

/// What the experimental speed projection does, for whoever switches it on.
const SPEED_PROJECTION_TEXT: &str = "Experimental, and despite the name not faster: Strata removes the model's refusal direction, so it hardly refuses requests any more.";

/// What picture reading costs and does, for whoever ticks it.
const PICTURES_TEXT: &str = "Lets the model read pictures. About 0.9 GB extra download. On cards under 24 GB, pictures are read on the CPU (a few seconds each).";

/// What switching picture reading off does.
const PICTURES_OFF_TEXT: &str = "The model stops reading pictures. The picture file stays on disk, so switching on again needs no download.";

#[derive(Clone, Copy)]
struct Actions {
    start: ServerAction<StartStrataJob>,
    cancel: ServerAction<CancelStrataJob>,
    summarize: ServerAction<GenerateUpdateSummary>,
    relay: ServerAction<SetRelay>,
    conversations: ServerAction<SetConversationCache>,
    delete_run: ServerAction<DeleteBenchmarkRun>,
    delete_model: ServerAction<DeleteBenchmarkModel>,
    /// The table of the last delete, and whether it was of a model's runs:
    /// its refusal shows under that table.
    last_delete: RwSignal<Option<(BenchmarkKind, bool)>>,
}

impl Actions {
    /// A button that asks, then deletes the run `id` of `model` from `at`.
    fn delete_run_button(
        &self,
        benchmark: BenchmarkKind,
        id: u64,
        model: &str,
        at: &str,
    ) -> impl IntoView + use<> {
        let action = self.delete_run;
        let last = self.last_delete;
        let confirm = expect_context::<Confirm>();
        let title = format!("Delete the run of {model} from {at}?");
        view! {
            <button
                type="button"
                class="ghost-danger"
                aria-label=format!("Delete run of {model} from {at}")
                disabled=move || action.pending().get()
                on:click=move |_| {
                    confirm
                        .ask(
                            Question {
                                title: title.clone(),
                                text: "It is gone from the table. This cannot be undone.".into(),
                                confirm: "Delete run",
                                danger: true,
                            },
                            move || {
                                last.set(Some((benchmark, false)));
                                action.dispatch(DeleteBenchmarkRun { benchmark, id });
                            },
                        );
                }
            >
                "Delete"
            </button>
        }
    }

    /// A button that asks, then deletes all runs of `model`, which is no
    /// longer installed. It sits under the model's name: on a phone the
    /// actions column has room for one button.
    fn delete_model_button(
        &self,
        benchmark: BenchmarkKind,
        model: &str,
        runs: usize,
    ) -> impl IntoView + use<> {
        let action = self.delete_model;
        let last = self.last_delete;
        let confirm = expect_context::<Confirm>();
        let model = model.to_string();
        let title = format!("Delete all runs of {model}?");
        let text = match runs {
            1 => "Its 1 run is gone from the table. This cannot be undone.".to_string(),
            n => format!("Its {n} runs are gone from the table. This cannot be undone."),
        };
        view! {
            <button
                type="button"
                class="link small danger"
                disabled=move || action.pending().get()
                on:click=move |_| {
                    let model = model.clone();
                    confirm
                        .ask(
                            Question {
                                title: title.clone(),
                                text: text.clone(),
                                confirm: "Delete all runs",
                                danger: true,
                            },
                            move || {
                                last.set(Some((benchmark, true)));
                                action
                                    .dispatch(DeleteBenchmarkModel {
                                        benchmark,
                                        model: model.clone(),
                                    });
                            },
                        );
                }
            >
                "Delete all runs"
            </button>
        }
    }

    /// Why the last delete in the `benchmark` table was refused, if it was.
    fn delete_error(&self, benchmark: BenchmarkKind) -> impl IntoView + use<> {
        let (run, model, last) = (self.delete_run, self.delete_model, self.last_delete);
        move || {
            let refused = match last.get() {
                Some((b, false)) if b == benchmark => run.value().get(),
                Some((b, true)) if b == benchmark => model.value().get(),
                _ => None,
            };
            refused
                .and_then(Result::err)
                .map(|e| view! { <p class="error" role="alert">{error_text(&e)}</p> })
        }
    }

    fn job(&self, kind: StrataJobKind) {
        self.start.dispatch(StartStrataJob {
            kind,
            family: None,
            size: None,
            context: None,
            model: None,
            speed_projection: None,
            pictures: None,
            tune_mode: None,
            tune_use: None,
            preset: None,
            options: None,
            env: None,
            profile: None,
            learn: None,
            new_profile: None,
            tokens: None,
            minutes: None,
        });
    }

    fn model_job(&self, kind: StrataJobKind, model: String) {
        self.start.dispatch(StartStrataJob {
            kind,
            family: None,
            size: None,
            context: None,
            model: Some(model),
            speed_projection: None,
            pictures: None,
            tune_mode: None,
            tune_use: None,
            preset: None,
            options: None,
            env: None,
            profile: None,
            learn: None,
            new_profile: None,
            tokens: None,
            minutes: None,
        });
    }

    fn speed_projection(&self, model: String, on: bool) {
        self.start.dispatch(StartStrataJob {
            kind: StrataJobKind::SetSpeedProjection,
            family: None,
            size: None,
            context: None,
            model: Some(model),
            speed_projection: Some(on),
            pictures: None,
            tune_mode: None,
            tune_use: None,
            preset: None,
            options: None,
            env: None,
            profile: None,
            learn: None,
            new_profile: None,
            tokens: None,
            minutes: None,
        });
    }

    fn pictures(&self, model: String, on: bool) {
        self.start.dispatch(StartStrataJob {
            kind: StrataJobKind::SetPictures,
            family: None,
            size: None,
            context: None,
            model: Some(model),
            speed_projection: None,
            pictures: Some(on),
            tune_mode: None,
            tune_use: None,
            preset: None,
            options: None,
            env: None,
            profile: None,
            learn: None,
            new_profile: None,
            tokens: None,
            minutes: None,
        });
    }

    fn set_context(&self, model: String, context: u32) {
        self.start.dispatch(StartStrataJob {
            kind: StrataJobKind::SetContext,
            family: None,
            size: None,
            context: Some(context),
            model: Some(model),
            speed_projection: None,
            pictures: None,
            tune_mode: None,
            tune_use: None,
            preset: None,
            options: None,
            env: None,
            profile: None,
            learn: None,
            new_profile: None,
            tokens: None,
            minutes: None,
        });
    }

    /// Saves the fields' texts as `model`'s engine options (none for a
    /// Strata that keeps none by hand) and engine environment.
    fn set_engine_settings(&self, model: String, options: Option<String>, env: String) {
        self.start.dispatch(StartStrataJob {
            kind: StrataJobKind::SetEngineSettings,
            family: None,
            size: None,
            context: None,
            model: Some(model),
            speed_projection: None,
            pictures: None,
            tune_mode: None,
            tune_use: None,
            preset: None,
            options,
            env: Some(env),
            profile: None,
            learn: None,
            new_profile: None,
            tokens: None,
            minutes: None,
        });
    }

    /// Uses, learns into or ends learning of a profile of `model`
    /// (`None`: the one Strata ships), or deletes it.
    fn expert_profile(&self, model: String, job: ExpertJob) {
        self.start.dispatch(StartStrataJob {
            kind: if job.delete {
                StrataJobKind::DeleteExpertProfile
            } else {
                StrataJobKind::ExpertProfile
            },
            family: None,
            size: None,
            context: None,
            model: Some(model),
            speed_projection: None,
            pictures: None,
            tune_mode: None,
            tune_use: None,
            preset: None,
            options: None,
            env: None,
            profile: job.profile,
            learn: Some(job.learn),
            new_profile: Some(job.new_profile),
            tokens: job.tokens,
            minutes: job.minutes,
        });
    }

    fn tune(&self, model: String, mode: TuneMode, usage: TuneUse) {
        self.start.dispatch(StartStrataJob {
            kind: StrataJobKind::Tune,
            family: None,
            size: None,
            context: None,
            model: Some(model),
            speed_projection: None,
            pictures: None,
            tune_mode: Some(mode),
            tune_use: Some(usage),
            preset: None,
            options: None,
            env: None,
            profile: None,
            learn: None,
            new_profile: None,
            tokens: None,
            minutes: None,
        });
    }

    /// Applies `preset` of `model`, or undoes it.
    fn preset(&self, model: String, preset: String, undo: bool) {
        self.start.dispatch(StartStrataJob {
            kind: if undo {
                StrataJobKind::UndoPreset
            } else {
                StrataJobKind::ApplyPreset
            },
            family: None,
            size: None,
            context: None,
            model: Some(model),
            speed_projection: None,
            pictures: None,
            tune_mode: None,
            tune_use: None,
            preset: Some(preset),
            options: None,
            env: None,
            profile: None,
            learn: None,
            new_profile: None,
            tokens: None,
            minutes: None,
        });
    }

    /// Turns `model`'s active preset off; the preset stays saved.
    fn preset_off(&self, model: String) {
        self.start.dispatch(StartStrataJob {
            kind: StrataJobKind::PresetOff,
            family: None,
            size: None,
            context: None,
            model: Some(model),
            speed_projection: None,
            pictures: None,
            tune_mode: None,
            tune_use: None,
            preset: None,
            options: None,
            env: None,
            profile: None,
            learn: None,
            new_profile: None,
            tokens: None,
            minutes: None,
        });
    }
}

/// What the Strata settings share: Strata as the PC service reported it, and the
/// actions that start and cancel jobs.
#[derive(Clone, Copy)]
struct Area {
    page: Resource<Result<StrataPage, ServerFnError>>,
    actions: Actions,
    live: Live,
    /// Counts the Strata jobs that ended. An install or a removal changed
    /// which models are installed, so a card that counts them fetches the
    /// model report again.
    job_ended: RwSignal<u32>,
}

impl Area {
    /// The running job, live once the stream answers; until then the one
    /// the page came with.
    fn job(&self, page: &StrataPage) -> Memo<Option<StrataJob>> {
        let first = page
            .info
            .as_ref()
            .and_then(|i| i.job.clone())
            .filter(|j| j.state == StrataJobState::Running);
        let live = self.live;
        Memo::new(move |_| match live.overview.get() {
            Some(o) => o.strata_job,
            None => first.clone(),
        })
    }

    /// Jobs wait while one runs; gaming mode refuses them.
    fn blocked(&self, page: &StrataPage) -> Signal<bool> {
        let job = self.job(page);
        let gaming = page.gaming;
        let start = self.actions.start;
        Signal::derive(move || gaming || job.with(Option::is_some) || start.pending().get())
    }
}

/// The Strata context a drawer group mounts on open: the page, the actions,
/// the state card and a running job's progress. Only one group is open at a
/// time, so only one provider is alive and `get_strata` runs only for the
/// group on screen.
#[component]
pub fn StrataProvider(children: Children) -> impl IntoView {
    let live = expect_context::<Live>();
    let actions = Actions {
        start: ServerAction::new(),
        cancel: ServerAction::new(),
        summarize: ServerAction::new(),
        relay: ServerAction::new(),
        conversations: ServerAction::new(),
        delete_run: ServerAction::new(),
        delete_model: ServerAction::new(),
        last_delete: RwSignal::new(None),
    };
    // The start of the failed job whose card was closed: a new page answer
    // must not bring it back.
    let closed_job = RwSignal::new(None::<u64>);
    // Counts up every few seconds while Strata writes the update summary.
    let tick = RwSignal::new(0u32);
    // Asked for again when a job ends, so the settings show the result.
    let job_ended = RwSignal::new(0u32);
    let running = Memo::new(move |_| {
        live.overview
            .with(|o| o.as_ref().is_some_and(|o| o.strata_job.is_some()))
    });
    Effect::new(move |was: Option<bool>| {
        let now = running.get();
        if was == Some(true) && !now {
            job_ended.update(|n| *n += 1);
        }
        now
    });
    // Counts the jobs the PC service took: a refused one changes nothing, and
    // asking again would build the models anew and drop an open dialog's text.
    let started = RwSignal::new(0u32);
    Effect::new(move || {
        if matches!(actions.start.value().get(), Some(Ok(()))) {
            started.update(|n| *n += 1);
        }
    });
    let page = Resource::new(
        move || {
            (
                started.get(),
                actions.cancel.version().get(),
                actions.summarize.version().get(),
                actions.relay.version().get(),
                actions.conversations.version().get(),
                actions.delete_run.version().get(),
                actions.delete_model.version().get(),
                job_ended.get(),
                tick.get(),
            )
        },
        |_| get_strata(),
    );
    #[cfg(feature = "hydrate")]
    {
        let writing = Memo::new(move |_| {
            page.get().and_then(|p| p.ok()).is_some_and(|p| {
                p.update
                    .is_some_and(|u| matches!(u.summary, UpdateSummary::Writing { .. }))
            })
        });
        let ticker = set_interval_with_handle(
            move || {
                if writing.get_untracked() {
                    tick.update(|n| *n += 1);
                }
            },
            SUMMARY_POLL,
        )
        .ok();
        on_cleanup(move || {
            if let Some(t) = ticker {
                t.clear();
            }
        });
    }
    let area = Area {
        page,
        actions,
        live,
        job_ended,
    };
    provide_context(area);
    view! {
        <StrataState live />
        {action_error(actions.start.value())}
        {action_error(actions.cancel.value())}
        {action_error(actions.summarize.value())}
        <Transition>
            {move || Suspend::new(async move {
                page.await
                    .ok()
                    .map(|p| {
                        let job = area.job(&p);
                        // The last job, if it failed: its card stays with the
                        // error and the last lines until closed or the next job.
                        let failed = p
                            .info
                            .as_ref()
                            .and_then(|i| i.job.clone())
                            .filter(|j| {
                                matches!(
                                    j.state,
                                    StrataJobState::Failed | StrataJobState::Interrupted
                                )
                            });
                        let problem = p
                            .problem
                            .clone()
                            .map(|text| view! { <p class="warning" role="status">{text}</p> });
                        let stale = p
                            .stale
                            .then(|| {
                                let text = p.as_of.as_ref().map_or_else(
                                    || "As of the last time the PC service answered.".to_string(),
                                    |at| format!("As of {at}, when the PC service last answered."),
                                );
                                view! { <p class="hint">{text}</p> }
                            });
                        let gaming = p
                            .gaming
                            .then(|| {
                                view! {
                                    <p class="warning" role="status">
                                        "Gaming mode is on: no Strata job starts until it is off."
                                    </p>
                                }
                            });
                        view! {
                            {problem}
                            {stale}
                            {gaming}
                            {move || {
                                job.get().map(|j| view! { <JobCard job=j cancel=actions.cancel /> })
                            }}
                            {move || {
                                (job.with(Option::is_none))
                                    .then(|| failed.clone())
                                    .flatten()
                                    .filter(|j| closed_job.get() != Some(j.started))
                                    .map(|j| view! { <FailedJob job=j closed=closed_job /> })
                            }}
                        }
                    })
            })}
        </Transition>
        {children()}
    }
}

/// Strata's state, live, with Force restart Strata while the PC is awake
/// and gaming mode is off, whatever state Strata is in.
#[component]
fn StrataState(live: Live) -> impl IntoView {
    let restart = ServerAction::<ForceRestartStrata>::new();
    let confirm = expect_context::<Confirm>();
    let ask = move |_| {
        confirm.ask(
            Question {
                title: "Force a Strata restart?".into(),
                text: "Strata is killed hard and started again: open requests fail, and a running Strata job is cancelled.".into(),
                confirm: "Restart Strata",
                danger: true,
            },
            move || {
                restart.dispatch(ForceRestartStrata {});
            },
        );
    };
    move || {
        let (badge, class, sentence, awake) = live.overview.with(|o| {
            o.as_ref().map(|o| {
                let (badge, class) = strata_badge(o);
                (
                    badge,
                    class,
                    strata_sentence(&o.strata),
                    o.pc == PcView::Awake,
                )
            })
        })?;
        let agent = live
            .overview
            .with(|o| o.as_ref().is_some_and(|o| o.setup.agent_configured));
        Some(view! {
            <section class="card strata-state" aria-label="Strata's state">
                <div class="strata-state-row">
                    <span class=format!("badge {class}")>{badge}</span>
                    <span class="muted">{sentence}</span>
                    {awake
                        .then(|| {
                            view! {
                                <button
                                    type="button"
                                    class="secondary"
                                    disabled=move || !agent || restart.pending().get()
                                    on:click=ask
                                >
                                    "Force restart Strata"
                                </button>
                            }
                        })}
                </div>
                {move || {
                    restart
                        .pending()
                        .get()
                        .then(|| view! { <p class="hint" role="status">"Restarting Strata …"</p> })
                }}
                {move || {
                    restart
                        .value()
                        .get()
                        .map(|r| match r {
                            Ok(forced) => {
                                view! { <p class="hint" role="status">{restart_text(&forced)}</p> }
                                    .into_any()
                            }
                            Err(e) => {
                                view! { <p class="error" role="alert">{error_text(&e)}</p> }
                                    .into_any()
                            }
                        })
                }}
            </section>
        })
    }
}

/// The result line of a forced Strata restart.
fn restart_text(forced: &ForcedRestart) -> String {
    let mut text = if forced.started {
        "Strata was killed and starts again; it loads the model now.".to_string()
    } else {
        "Strata was killed and stays stopped: nothing to start (no start script set up, or auto-start is off), the start failed (see the Strata output), or a Strata job took over.".to_string()
    };
    if let Some(kind) = forced.cancelled_job {
        text.push_str(&format!(" Cancelled job: {}.", strata_job_label(kind)));
    }
    text
}

/// A settings group's content once Strata's state has arrived.
fn with_page<V: IntoView + 'static>(
    content: impl Fn(Area, StrataPage) -> V + Clone + Send + Sync + 'static,
) -> impl IntoView {
    let area = expect_context::<Area>();
    view! {
        <Transition fallback=|| view! { <p class="hint">"Loading …"</p> }>
            {
                let content = content.clone();
                move || {
                    let content = content.clone();
                    Suspend::new(async move {
                        match area.page.await {
                            Ok(p) => content(area, p).into_any(),
                            Err(e) => view! { <p class="error">{error_text(&e)}</p> }.into_any(),
                        }
                    })
                }
            }
        </Transition>
    }
}

#[component]
pub fn ModelsTab() -> impl IntoView {
    with_page(|area, page| {
        let blocked = area.blocked(&page);
        let actions = area.actions;
        match page.info {
            None => ().into_any(),
            Some(info) if !info.installed => view! { <Install info actions blocked /> }.into_any(),
            Some(info) => {
                let energy = page.energy;
                let counts = page.expert_counts;
                let saved = info.conversation_cache.clone().map(|cache| {
                    let installed: Vec<String> = info.models.iter().map(|m| m.id.clone()).collect();
                    let active = info.models.iter().any(|m| m.active);
                    view! {
                        <SavedConversations
                            cache
                            installed
                            active
                            action=actions.conversations
                            blocked
                        />
                    }
                });
                view! {
                    <Models info=info.clone() energy counts actions blocked />
                    {saved}
                    <BenchmarkRun actions blocked />
                }
                .into_any()
            }
        }
    })
}

/// The Benchmarks page (`/admin/benchmarks`): the single home of the
/// benchmarks — the speed benchmark's table with the buttons that run one or
/// compare them all, and the two code benchmark cards below it. The Models
/// page keeps a run action for the active model, whose results land here.
#[component]
pub fn BenchmarksTab() -> impl IntoView {
    // The code benchmark cards load on their own, outside the page's
    // Suspend: a resource created inside them does not hydrate.
    view! {
        {with_page(|area, page| {
            let blocked = area.blocked(&page);
            let actions = area.actions;
            match page.info {
                None => ().into_any(),
                Some(info) if !info.installed => view! { <Install info actions blocked /> }.into_any(),
                Some(info) => {
                    view! { <Benchmarks info history=page.benchmarks actions blocked /> }.into_any()
                }
            }
        })}
        <CodeBenchCard suite=CodeBenchSuite::Code />
        <CodeBenchCard suite=CodeBenchSuite::Extended />
    }
}

/// The Models page's own benchmark action: it measures the active model.
/// The results table and the comparison live on the Benchmarks page.
#[component]
fn BenchmarkRun(actions: Actions, blocked: Signal<bool>) -> impl IntoView {
    view! {
        <section class="card">
            <h2>"Benchmark"</h2>
            <p class="muted small">
                "Run benchmark measures the active model; requests wait while it runs. The table of results lives on the "
                <a href="/admin/benchmarks">"Benchmarks page"</a> "."
            </p>
            <div class="actions">
                <button
                    type="button"
                    class="secondary"
                    disabled=move || blocked.get()
                    on:click=move |_| actions.job(StrataJobKind::Benchmark)
                >
                    "Run benchmark"
                </button>
            </div>
        </section>
    }
}

#[component]
pub fn VersionTab() -> impl IntoView {
    with_page(|area, page| {
        let blocked = area.blocked(&page);
        let actions = area.actions;
        let update = page.update;
        let asleep = page.stale;
        match page.info {
            None => update
                .map(|update| {
                    view! {
                        <section class="card">
                            <h2>"Update"</h2>
                            <Changes update actions blocked />
                        </section>
                    }
                })
                .into_any(),
            Some(info) if !info.installed => not_installed().into_any(),
            Some(info) => view! { <Version info update asleep actions blocked /> }.into_any(),
        }
    })
}

#[component]
pub fn ConnectionTab() -> impl IntoView {
    view! {
        {with_page(|area, page| {
            let unreported = page.key_unreported;
            let key = page
                .info
                .filter(|i| i.installed)
                .map(|_| view! { <StrataKey unreported /> });
            let downloads = page.downloads_unreported.then(|| {
                view! { <p class="warning" role="status">{TOO_OLD_FOR_DOWNLOADS}</p> }
            });
            view! {
                <Relay view=page.relay action=area.actions.relay />
                {key}
                {downloads}
            }
        })}
        <JudgeModels />
        <SettingsSections sections=&[
            &STRATA_CONNECTION,
            &STRATA_JUDGE,
            &STRATA_TIMEOUTS,
            &STRATA_DOWNLOADS,
        ] />
    }
}

fn not_installed() -> impl IntoView {
    view! {
        <p class="hint">
            "Strata is not set up on the PC yet. "
            <a href="/admin/strata">"Set it up under Models."</a>
        </p>
    }
}

fn action_error(
    value: impl Get<Value = Option<Result<(), ServerFnError>>> + Send + Sync + 'static,
) -> impl IntoView {
    move || {
        value
            .get()
            .and_then(|r| r.err())
            .map(|e| view! { <p class="error" role="alert">{error_text(&e)}</p> })
    }
}

/// `81.0 GB`.
fn gb(value: f64) -> String {
    format!("{value:.1} GB")
}

fn bytes_gb(bytes: u64) -> String {
    gb(bytes as f64 / 1e9)
}

/// `1:05 h` or `4 min`.
fn eta_text(secs: u64) -> String {
    let mins = secs.div_ceil(60);
    if mins >= 60 {
        format!("{}:{:02} h", mins / 60, mins % 60)
    } else {
        format!("{mins} min")
    }
}

/// How long a job has run, as the tune's step log counts it: `12m`,
/// `1h 05m`.
fn running_text(secs: u64) -> String {
    let minutes = secs / 60;
    match minutes {
        0..60 => format!("{minutes}m"),
        _ => format!("{}h {:02}m", minutes / 60, minutes % 60),
    }
}

/// A running tune's measurements, one row each: the model's own settings
/// (Strata's `base`) in plain words, the others with their difference from
/// them, and the fastest marked.
fn speed_rows(speeds: &[TuneSpeed]) -> Vec<String> {
    let base = speeds.iter().find(|s| s.label == "base").map(|s| s.tok_s);
    // The first of equally fast ones.
    let fastest = speeds
        .iter()
        .enumerate()
        .fold(None, |best: Option<(usize, f64)>, (i, s)| match best {
            Some((_, tok_s)) if tok_s >= s.tok_s => best,
            _ => Some((i, s.tok_s)),
        })
        .map(|(i, _)| i);
    speeds
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut row = if s.label == "base" {
                format!("Your current settings: {:.1} tok/s", s.tok_s)
            } else {
                format!("{}: {:.1} tok/s", s.label, s.tok_s)
            };
            if let Some(base) = base.filter(|b| *b > 0.0)
                && s.label != "base"
            {
                row.push_str(&format!(" ({:+.1} %)", (s.tok_s / base - 1.0) * 100.0));
            }
            if fastest == Some(i) && speeds.len() > 1 {
                row.push_str(" · fastest so far");
            }
            row
        })
        .collect()
}

/// What a job does, with its model: `Loading model coder-IQ1_M`.
fn job_title(job: &StrataJob) -> String {
    match &job.model {
        Some(m) => format!("{} {m}", strata_job_label(job.kind)),
        None => strata_job_label(job.kind).to_string(),
    }
}

/// A job that failed: what it did, why it failed and its last lines.
#[component]
fn FailedJob(job: StrataJob, closed: RwSignal<Option<u64>>) -> impl IntoView {
    let what = job_title(&job);
    let (title, reason) = match job.state {
        StrataJobState::Interrupted => (
            format!("{what} was interrupted"),
            "The PC service restarted while it ran.",
        ),
        _ => (
            format!("{what} failed"),
            "The PC service gave no reason; the lines below are the job's last output.",
        ),
    };
    let error = job.error.clone().unwrap_or_else(|| reason.into());
    let started = job.started;
    let lines = job.lines.join("\n");
    view! {
        <section class="card job failed-job" role="status">
            <div class="card-head">
                <h2>{title}</h2>
            </div>
            <p class="error">{error}</p>
            {(!lines.is_empty()).then(|| view! { <pre class="lines">{lines}</pre> })}
            <div class="actions">
                <button type="button" class="secondary" on:click=move |_| closed.set(Some(started))>
                    "Close"
                </button>
            </div>
        </section>
    }
}

#[component]
fn JobCard(job: StrataJob, cancel: ServerAction<CancelStrataJob>) -> impl IntoView {
    let title = job_title(&job);
    let mut figures = Vec::new();
    if let (Some(done), Some(total)) = (job.done_bytes, job.total_bytes) {
        figures.push(format!("{} of {}", bytes_gb(done), bytes_gb(total)));
    }
    if let Some(speed) = job.bytes_per_sec {
        figures.push(format!("{:.1} MB/s", speed as f64 / 1e6));
    }
    if let Some(eta) = job.eta_secs {
        figures.push(format!("about {} left", eta_text(eta)));
    }
    let lines = job.lines.join("\n");
    let speeds = speed_rows(&job.speeds);
    let confirm = expect_context::<Confirm>();
    // Before its first measurement a tune has no share to show, and Strata
    // may not write again until it ends: the time it runs shows it moves.
    let running_for = (job.kind == StrataJobKind::Tune && job.percent.is_none()).then(|| {
        let live = expect_context::<Area>().live;
        let started = job.started;
        move || {
            live.now().map(|now| {
                let text = format!("Running for {}", running_text(now.saturating_sub(started)));
                view! { <p class="hint">{text}</p> }
            })
        }
    });
    view! {
        <section class="card job" role="status">
            <div class="card-head">
                <h2>{title}</h2>
                {job.percent.map(|p| view! { <span class="muted small">{format!("{p} %")}</span> })}
            </div>
            {job.step.map(|s| view! { <p>{format!("Step {s}")}</p> })}
            {running_for}
            {job
                .percent
                .map(|p| {
                    view! { <progress max="100" value=p.to_string() aria-label="Progress"></progress> }
                })}
            {(!figures.is_empty()).then(|| view! { <p class="hint">{figures.join(" · ")}</p> })}
            {(!lines.is_empty()).then(|| view! { <pre class="lines">{lines}</pre> })}
            {(!speeds.is_empty())
                .then(|| {
                    view! {
                        <p class="hint">"Measured so far"</p>
                        <ul class="speeds">
                            {speeds.into_iter().map(|r| view! { <li>{r}</li> }).collect_view()}
                        </ul>
                    }
                })}
            <p class="muted small">
                "The PC stays awake and other Strata actions wait until this has finished."
            </p>
            <div class="actions">
                <button
                    type="button"
                    class="secondary"
                    disabled=move || cancel.pending().get()
                    on:click=move |_| {
                        confirm
                            .ask(
                                Question {
                                    title: "Cancel the job?".into(),
                                    text: "A download continues from the same point next time."
                                        .into(),
                                    confirm: "Cancel job",
                                    danger: true,
                                },
                                move || {
                                    cancel.dispatch(CancelStrataJob {});
                                },
                            );
                    }
                >
                    "Cancel job"
                </button>
            </div>
        </section>
    }
}

/// Size, context and the button for a model download; for the setup and
/// for another model.
#[component]
fn ModelChoice(
    info: StrataInfo,
    /// Sizes to leave out, e.g. those installed already.
    skip: Vec<String>,
    kind: StrataJobKind,
    button: &'static str,
    actions: Actions,
    blocked: Signal<bool>,
) -> impl IntoView {
    let sizes: Vec<StrataSize> = info
        .catalog
        .iter()
        .filter(|s| !skip.contains(&s.id))
        .cloned()
        .collect();
    if let Some(why) = info.catalog_unreadable.clone() {
        return view! {
            <p class="hint">"Update Strata to choose a model."</p>
            <p class="muted small">{format!("Strata's model list could not be read: {why}")}</p>
        }
        .into_any();
    }
    if info.catalog_reading {
        return view! { <p class="hint">"Reading Strata's model list…"</p> }.into_any();
    }
    if info.catalog.is_empty() {
        return view! { <p class="hint">"Strata's model list comes with Strata."</p> }.into_any();
    }
    if sizes.is_empty() {
        return view! { <p class="hint">"Every model on Strata's list is installed already."</p> }
            .into_any();
    }
    let first = info
        .recommended
        .clone()
        .filter(|r| sizes.iter().any(|s| &s.id == r))
        // Never Gyro, as setup never pre-selects it.
        .or_else(|| {
            sizes
                .iter()
                .find(|s| s.fits && !s.memory_with_vram)
                .map(|s| s.id.clone())
        })
        .unwrap_or_else(|| sizes[0].id.clone());
    let choice = RwSignal::new(first);
    let context = RwSignal::new(info.default_context);
    let speed_projection = RwSignal::new(false);
    let pictures = RwSignal::new(true);
    let takes = |field: fn(&StrataSize, &StrataFamily) -> bool| {
        let sizes = sizes.clone();
        let families = info.families.clone();
        Memo::new(move |_| {
            choice.with(|id| {
                sizes
                    .iter()
                    .filter(|s| &s.id == id)
                    .any(|s| families.iter().any(|f| f.id == s.family && field(s, f)))
            })
        })
    };
    let takes_projection = takes(|_, f| f.speed_projection);
    // Per size from Strata's catalog; an older PC service says it per family.
    let takes_pictures = takes(|s, f| s.pictures.unwrap_or(f.pictures));
    // Strata's words about the chosen size.
    let strata_words = {
        let sizes = sizes.clone();
        move || {
            choice.with(|id| {
                let size = sizes.iter().find(|s| &s.id == id)?;
                let verdict = size.verdict.as_ref().map(|v| format!("On this PC: {v}."));
                let about =
                    (!size.about.is_empty()).then(|| format!("{}.", capitalized(&size.about)));
                let text = [about, verdict]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" ");
                (!text.is_empty()).then(|| view! { <p class="hint">{text}</p> })
            })
        }
    };
    let family_title = |id: &str| {
        info.families
            .iter()
            .find(|f| f.id == id)
            .map_or_else(|| id.to_string(), |f| f.title.clone())
    };
    let options = sizes
        .iter()
        .map(|s| {
            // Gyro's memory is RAM and VRAM together.
            let memory = if s.memory_with_vram {
                "RAM + VRAM"
            } else {
                "RAM"
            };
            let mut text = format!(
                "{} {} · {} download · needs {} GB {memory}",
                family_title(&s.family),
                s.size,
                gb(s.download_gb),
                s.ram_gb
            );
            if info.recommended.as_deref() == Some(s.id.as_str()) {
                text.push_str(" (recommended)");
            }
            if s.experimental {
                text.push_str(" (experimental)");
            }
            match s.verdict.as_deref().map(verdict_head) {
                // Strata's verdict; "fits" goes without saying.
                Some(head) if head != "fits" => text.push_str(&format!(" ({head})")),
                Some(_) => {}
                None if !s.fits => text.push_str(&format!(" (not enough {memory})")),
                None => {}
            }
            if s.partly_downloaded {
                text.push_str(" (partly downloaded)");
            }
            let id = s.id.clone();
            let selected = move || choice.with(|c| *c == id);
            view! {
                <option value=s.id.clone() selected=selected>
                    {text}
                </option>
            }
        })
        .collect_view();
    let contexts = info
        .contexts
        .iter()
        .map(|&c| {
            let mut text = format!("{}K tokens", c / 1024);
            if c == info.default_context {
                text.push_str(" (recommended)");
            }
            view! {
                <option value=c.to_string() selected=move || context.get() == c>
                    {text}
                </option>
            }
        })
        .collect_view();
    let room = match info.vram_gb {
        Some(vram) => format!("The PC has {} RAM and {} VRAM.", gb(info.ram_gb), gb(vram)),
        None => format!("The PC has {} RAM.", gb(info.ram_gb)),
    };
    let disk = info
        .disk_free_gb
        .map(|free| format!(" Free on the drive of {}: {}.", info.data_dir, gb(free)));
    let start = move |_| {
        let id = choice.get();
        let Some(size) = sizes.iter().find(|s| s.id == id) else {
            return;
        };
        actions.start.dispatch(StartStrataJob {
            kind,
            family: Some(size.family.clone()),
            size: Some(size.size.clone()),
            context: Some(context.get()),
            model: None,
            speed_projection: Some(takes_projection.get() && speed_projection.get()),
            pictures: Some(takes_pictures.get() && pictures.get()),
            tune_mode: None,
            tune_use: None,
            preset: None,
            options: None,
            env: None,
            profile: None,
            learn: None,
            new_profile: None,
            tokens: None,
            minutes: None,
        });
    };
    let picker = format!("{kind:?}-size");
    let ctx = format!("{kind:?}-context");
    let projection = format!("{kind:?}-speed-projection");
    let pictures_field = format!("{kind:?}-pictures");
    view! {
        <div class="stack">
            <div>
                <label for=picker.clone()>"Model"</label>
                <select
                    id=picker
                    on:change=move |ev| {
                        choice.set(event_target_value(&ev));
                        // A tick counts only for the model it was given for.
                        speed_projection.set(false);
                    }
                >
                    {options}
                </select>
                {strata_words}
            </div>
            <div>
                <label for=ctx.clone()>"Context"</label>
                <select
                    id=ctx
                    on:change=move |ev| {
                        if let Ok(c) = event_target_value(&ev).parse() {
                            context.set(c);
                        }
                    }
                >
                    {contexts}
                </select>
                <p class="hint">{room}{disk}</p>
            </div>
            <Show when=move || takes_projection.get()>
                <div>
                    <input
                        id=projection.clone()
                        type="checkbox"
                        prop:checked=move || speed_projection.get()
                        on:change=move |ev| speed_projection.set(event_target_checked(&ev))
                    />
                    <label for=projection.clone() class="inline">
                        " Experimental speed projection"
                    </label>
                    <p class="hint">
                        {SPEED_PROJECTION_TEXT}
                        " Clients can switch it off per request with "
                        <code>"\"experimental_speed_projection\": false"</code>
                        "."
                    </p>
                </div>
            </Show>
            <Show when=move || takes_pictures.get()>
                <div>
                    <input
                        id=pictures_field.clone()
                        type="checkbox"
                        prop:checked=move || pictures.get()
                        on:change=move |ev| pictures.set(event_target_checked(&ev))
                    />
                    <label for=pictures_field.clone() class="inline">
                        " Pictures"
                    </label>
                    <p class="hint">{PICTURES_TEXT}</p>
                </div>
            </Show>
            <div>
                <button type="button" disabled=move || blocked.get() on:click=start>
                    {button}
                </button>
            </div>
        </div>
    }
    .into_any()
}

/// The head of Strata's verdict for a list entry: `tight` of `tight: it
/// needs …`, `fits in the low-RAM mode` of `fits in the low-RAM mode
/// (slower: …)`.
fn verdict_head(verdict: &str) -> &str {
    verdict.split([':', '(']).next().unwrap_or(verdict).trim()
}

/// Strata writes its descriptions in lower case, as the middle of a line.
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

#[component]
fn Install(info: StrataInfo, actions: Actions, blocked: Signal<bool>) -> impl IntoView {
    // An older PC service offers its own model list before Strata is there
    // and installs Strata only with a model.
    if !info.catalog.is_empty() {
        return view! {
            <section class="card">
                <h2>"Set up Strata"</h2>
                <p class="muted">
                    "Strata is not set up on the PC yet. The PC service downloads Strata, sets it up with the model you choose and starts it. It also creates the Strata key and enters it in the proxy."
                </p>
                <ModelChoice
                    info
                    skip=vec![]
                    kind=StrataJobKind::Install
                    button="Set up Strata"
                    actions
                    blocked
                />
            </section>
        }
        .into_any();
    }
    view! {
        <section class="card">
            <h2>"Set up Strata"</h2>
            <p class="muted">
                "Strata is not set up on the PC yet. The PC service downloads the Strata Terminal and the engine for this PC. Then you choose the first model from Strata's own list."
            </p>
            <div>
                <button
                    type="button"
                    disabled=move || blocked.get()
                    on:click=move |_| actions.job(StrataJobKind::Install)
                >
                    "Set up Strata"
                </button>
            </div>
        </section>
    }
    .into_any()
}

#[component]
fn Models(
    info: StrataInfo,
    /// Each model's energy per 1000 tokens.
    energy: Vec<ModelEnergy>,
    /// How far each learned expert profile has learned.
    counts: Vec<ExpertCounts>,
    actions: Actions,
    blocked: Signal<bool>,
) -> impl IntoView {
    // The token unit of every model's energy line; the switch at the top of
    // the list sets it for all models at once. The server draws 1k; after
    // hydration the unit remembered in this browser takes over.
    let unit = RwSignal::new(TokenUnit::default());
    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| unit.set(crate::energy::stored_unit()));
    }
    let installed: Vec<String> = info.models.iter().map(|m| m.id.clone()).collect();
    let models = info
        .models
        .iter()
        .cloned()
        .map(|m| {
            let takes_projection = info
                .families
                .iter()
                .any(|f| f.speed_projection && m.family.as_deref() == Some(f.id.as_str()));
            let contexts = info.contexts.clone();
            let default_context = info.default_context;
            let energy = energy.iter().find(|e| e.model == m.id).cloned();
            let counts: Vec<ExpertCounts> =
                counts.iter().filter(|c| c.model == m.id).cloned().collect();
            view! {
                <ModelRow model=m takes_projection contexts default_context energy counts unit=unit.into() actions blocked />
            }
        })
        .collect_view();
    // Only with word from the PC service on the sampling: an older one does not say.
    let sampling_note = info.models.iter().any(|m| m.sampling.is_some()).then(|| {
        view! {
            <p class="hint">
                "Sampling for requests that send none, from the model card unless marked. "
                "A client's own sampling fields still win."
            </p>
        }
    });
    // Right after setting up Strata: the first model, which Strata then
    // starts with. It also creates the Strata key.
    if info.models.is_empty() {
        return view! {
            <section class="card">
                <h2>"Choose the first model"</h2>
                <p class="muted">
                    "Strata is set up. The PC service downloads the model you choose, starts Strata with it and enters the Strata key in the proxy."
                </p>
                <ModelChoice
                    info
                    skip=vec![]
                    kind=StrataJobKind::AddModel
                    button="Load model"
                    actions
                    blocked
                />
            </section>
        }
        .into_any();
    }
    view! {
        <section class="card">
            <h2>"Installed models"</h2>
            <div class="chips" role="group" aria-labelledby="energy-per-label">
                <span class="muted small" id="energy-per-label">"Energy per"</span>
                {UNIT_CHOICES
                    .iter()
                    .map(|to| unit_choice(unit, *to))
                    .collect::<Vec<_>>()}
            </div>
            <ul class="list">{models}</ul>
            {sampling_note}
        </section>
        <section class="card">
            <h2>"Load another model"</h2>
            <ModelChoice
                info
                skip=installed
                kind=StrataJobKind::AddModel
                button="Load model"
                actions
                blocked
            />
        </section>
    }
    .into_any()
}

/// The token units the *Models* settings can show its energy lines in.
const UNIT_CHOICES: &[TokenUnit] = &[TokenUnit::Thousand, TokenUnit::Million];

/// One unit the page can press, remembered in this browser (energy.rs).
fn unit_choice(unit: RwSignal<TokenUnit>, to: TokenUnit) -> impl IntoView {
    let pressed = move || unit.with(|u| *u == to);
    view! {
        <button
            type="button"
            class="chip"
            aria-pressed=move || if pressed() { "true" } else { "false" }
            on:click=move |_| {
                unit.set(to);
                crate::energy::store_unit(to);
            }
        >
            {to.name()}
        </button>
    }
}

#[component]
fn ModelRow(
    model: StrataModel,
    /// Its family offers the speed projection.
    takes_projection: bool,
    /// The contexts setup offers, and its pick.
    contexts: Vec<u32>,
    default_context: u32,
    /// Its energy figures, if the proxy has any for it.
    energy: Option<ModelEnergy>,
    /// How far its learned expert profiles have learned.
    counts: Vec<ExpertCounts>,
    /// The token unit of the energy line, shared with the switch.
    unit: Signal<TokenUnit>,
    actions: Actions,
    blocked: Signal<bool>,
) -> impl IntoView {
    let size = bytes_gb(model.disk_bytes);
    // The energy line follows the switch on top of the list, at once and
    // without asking the proxy again.
    let energy_line = move || {
        energy
            .as_ref()
            .and_then(|e| crate::energy::model_energy_line(e, unit.get()))
    };
    // A Qwen4 build has a list of its own, past the switched limit too.
    let contexts = match model.contexts.clone() {
        Some(own) => own,
        None => contexts
            .into_iter()
            .filter(|&c| c <= MAX_SWITCHED_CONTEXT)
            .collect(),
    };
    // Only with word from the PC service on the context: an older one does not say.
    // Without Strata's catalog there are no contexts to offer.
    let switch = model
        .context
        .filter(|_| !contexts.is_empty())
        .map(|current| {
            view! {
                <ContextSwitch
                    id=model.id.clone()
                    active=model.active
                    current
                    contexts
                    default_context
                    actions
                    blocked
                />
            }
        });
    let mut meta = match &model.size {
        Some(quant) if *quant != model.id => format!("{quant} · {size}"),
        _ => size.clone(),
    };
    if let Some(context) = model.context {
        meta.push_str(&format!(" · {}K context", context / 1024));
    }
    if let Some(recovery) = &model.loop_recovery {
        meta.push_str(match recovery.as_str() {
            "recover" => " · loop recovery on",
            "stop" => " · loop recovery stops the reply",
            _ => " · loop recovery off",
        });
    }
    if let Some(pictures) = model.pictures {
        meta.push_str(match pictures {
            Pictures::Gpu => " · Pictures: on (GPU)",
            Pictures::Cpu => " · Pictures: on (CPU)",
            Pictures::Off => " · Pictures: off",
        });
    }
    let activate = (!model.active).then(|| {
        let id = model.id.clone();
        view! {
            <button
                type="button"
                class="secondary"
                disabled=move || blocked.get()
                on:click=move |_| actions.model_job(StrataJobKind::Activate, id.clone())
            >
                "Make active"
            </button>
        }
    });
    let delete = (!model.active).then(|| {
        let delete = model.id.clone();
        let title = format!("Delete {}?", model.id);
        // What other models use too stays; an older PC service does not say.
        let frees = bytes_gb(model.removable_bytes.unwrap_or(model.disk_bytes));
        let text = format!("This frees {frees} on the PC. You can load it again later.");
        let confirm = expect_context::<Confirm>();
        view! {
            <button
                type="button"
                class="ghost-danger push"
                disabled=move || blocked.get()
                on:click=move |_| {
                    let delete = delete.clone();
                    confirm
                        .ask(
                            Question {
                                title: title.clone(),
                                text: text.clone(),
                                confirm: "Delete model",
                                danger: true,
                            },
                            move || actions.model_job(StrataJobKind::Delete, delete.clone()),
                        );
                }
            >
                "Delete"
            </button>
        }
    });
    // Only with word from the PC service on its state: an older one does not say.
    let projection = model.speed_projection.filter(|_| takes_projection).map(|on| {
        let id = model.id.clone();
        let (label, question) = if on {
            (
                "Switch speed projection off",
                Question {
                    title: format!("Switch the speed projection off for {id}?"),
                    text: "The model answers as it was trained again.".into(),
                    confirm: "Switch off",
                    danger: false,
                },
            )
        } else {
            (
                "Switch speed projection on",
                Question {
                    title: format!("Switch the speed projection on for {id}?"),
                    text: SPEED_PROJECTION_TEXT.into(),
                    confirm: "Switch on",
                    danger: false,
                },
            )
        };
        let confirm = expect_context::<Confirm>();
        view! {
            <button
                type="button"
                class="secondary"
                disabled=move || blocked.get()
                on:click=move |_| {
                    let id = id.clone();
                    confirm.ask(question.clone(), move || actions.speed_projection(id.clone(), !on));
                }
            >
                {label}
            </button>
        }
    });
    // Only with word from the PC service on the picture state: an older one
    // does not say. Switching runs setup for that model again.
    let pictures = model.pictures.map(|current| {
        let on = current == Pictures::Off;
        let id = model.id.clone();
        let label = if on {
            "Switch picture reading on"
        } else {
            "Switch picture reading off"
        };
        let question = Question {
            title: format!(
                "Switch picture reading {} for {id}?",
                if on { "on" } else { "off" }
            ),
            text: if on { PICTURES_TEXT } else { PICTURES_OFF_TEXT }.into(),
            confirm: if on { "Switch on" } else { "Switch off" },
            danger: false,
        };
        let confirm = expect_context::<Confirm>();
        view! {
            <button
                type="button"
                class="secondary"
                disabled=move || blocked.get()
                on:click=move |_| {
                    let id = id.clone();
                    confirm.ask(question.clone(), move || actions.pictures(id.clone(), on));
                }
            >
                {label}
            </button>
        }
    });
    let sampling = model.sampling.as_ref().map(sampling_lines);
    let last_tune = model
        .last_tune
        .as_ref()
        .map(|tune| view! { <p class="muted small">{last_tune_text(tune)}</p> });
    let expert_line = model.expert_profiles.as_ref().and_then(|p| {
        let name = p.active.as_deref();
        let c = name.and_then(|n| counts.iter().find(|c| c.profile == n));
        crate::expert::card_line(name, p.learning && !p.held, c)
            .map(|text| view! { <p class="muted small expert-line">{text}</p> })
    });
    let presets = model.presets.as_ref();
    let preset_line = presets
        .and_then(preset_text)
        .map(|text| view! { <p class="muted small preset-line">{text}</p> });
    let preset_button = presets
        .and_then(|p| p.latest.clone())
        .map(|preset| view! { <PresetButton model=model.id.clone() preset actions blocked /> });
    // Only from a PC service that knows the job, which came with `env`.
    let preset_off = presets
        .and_then(|p| p.latest.clone())
        .filter(|preset| preset.active && model.env.is_some())
        .map(|preset| view! { <PresetOff model=model.id.clone() preset actions blocked /> });
    // Only from a PC service that knows the job that saves them.
    let engine = model.env.clone().map(|env| {
        let started = model.started_args.clone().unwrap_or_default();
        let preset = presets.and_then(|p| p.latest.clone());
        let expert = model.expert_profiles.clone();
        let counts = counts.clone();
        view! {
            <EngineSettings
                id=model.id.clone()
                active=model.active
                user=model.user_args.clone()
                env
                started
                preset
                expert
                counts
                actions
                blocked
            />
        }
        .into_any()
    });
    // Only with word from the PC service: an older one does not say.
    let tune = match (model.tunable, model.tune_unavailable.clone()) {
        (Some(true), _) => {
            Some(view! { <Tune model=model.id.clone() actions blocked /> }.into_any())
        }
        (Some(false), why) => Some(
            view! {
                <span class="muted small">
                    {why.unwrap_or_else(|| "Strata's tuner cannot tune this model".into())}
                </span>
            }
            .into_any(),
        ),
        (None, _) => None,
    };
    // Name and state on top, what it runs with below, then the context and
    // one row of buttons in the same order for each model; Delete stands apart.
    view! {
        <li class="model">
            <div class="model-head">
                <p class="strong">{model.id.clone()}</p>
                {model
                    .active
                    .then(|| {
                        view! {
                            <span class="badge is-ok">
                                <span class="dot"></span>
                                "Active"
                            </span>
                        }
                    })}
                {(model.speed_projection == Some(true))
                    .then(|| {
                        view! {
                            <span class="badge is-warn">
                                <span class="dot"></span>
                                "Speed projection on"
                            </span>
                        }
                    })}
            </div>
            <p class="muted small">{meta}</p>
            {move || energy_line().map(|line| view! { <p class="muted small">{line}</p> })}
            {sampling}
            {last_tune}
            {preset_line}
            {expert_line}
            {switch}
            <div class="model-actions">
                {activate}{projection}{pictures}{engine}<OptimizationPrompt model=model.id.clone() />{preset_button}{preset_off}{tune}
                {delete}
            </div>
        </li>
    }
}

/// *Engine settings* for one model: a dialog with its engine options set by
/// hand (`user_args`, one option per line) and its engine environment
/// (`env`, one `NAME=value` per line), the args Strata starts it with and
/// one *Save* for both. Opened, it shows what the PC service reported; it
/// stays open with the reason when the save is refused, so nothing typed
/// is lost.
#[component]
fn EngineSettings(
    id: String,
    active: bool,
    /// `None` for a Strata that keeps no options by hand.
    user: Option<Vec<String>>,
    env: BTreeMap<String, String>,
    started: Vec<String>,
    preset: Option<StrataPreset>,
    /// `None` from a PC service before expert profiles, for an old Strata
    /// folder and for a model without a shipped profile.
    expert: Option<ExpertProfiles>,
    counts: Vec<ExpertCounts>,
    actions: Actions,
    blocked: Signal<bool>,
) -> impl IntoView {
    let dialog = NodeRef::<Dialog>::new();
    let saved_options = user.as_ref().map(|user| option_lines(user, '\n'));
    let saved_env = env_lines(&env);
    let options = RwSignal::new(saved_options.clone().unwrap_or_default());
    let env_text = RwSignal::new(saved_env.clone());
    let title_id = format!("engine-title-{id}");
    let labelled_by = title_id.clone();
    let options_id = format!("{id}-engine-options");
    let env_id = format!("{id}-engine-env");
    let title = format!("Engine settings for {id}");
    let preset = preset.filter(applied);
    let at_risk = learned_profile_at_risk(
        &started,
        preset.as_ref().map_or(&[][..], |p| p.settings.as_slice()),
    );
    let preset_note = preset.map(|p| {
        let sets: Vec<&String> = p
            .settings
            .iter()
            .filter(|s| !s.starts_with("per request"))
            .collect();
        let text = if sets.is_empty() {
            format!("Preset {} is active; its settings win over these.", p.name)
        } else {
            let sets: Vec<&str> = sets.iter().map(|s| s.as_str()).collect();
            format!(
                "Preset {} is active and sets {}, which win over these.",
                p.name,
                sets.join(", ")
            )
        };
        view! { <p class="muted small">{text}</p> }
    });
    let started_line = (!started.is_empty())
        .then(|| format!("Strata starts with: {}", option_lines(&started, ' ')));
    let option_rows = user.as_ref().map_or(2, |user| {
        (user.iter().filter(|a| a.starts_with("--")).count() + 1).clamp(3, 12)
    });
    let env_rows = (env.len() + 1).clamp(3, 12);
    let close = move || {
        if let Some(d) = dialog.get() {
            d.close();
        }
    };
    // The save's way: sent, then seen pending, then its answer.
    let saving = RwSignal::new(Saving::Idle);
    let refused = RwSignal::new(None::<String>);
    Effect::new(move || {
        let pending = actions.start.pending().get();
        match saving.get() {
            Saving::Sent if pending => saving.set(Saving::Pending),
            Saving::Pending if !pending => {
                saving.set(Saving::Idle);
                match actions.start.value().get_untracked() {
                    Some(Err(e)) => refused.set(Some(error_text(&e))),
                    _ => close(),
                }
            }
            _ => {}
        }
    });
    let (open_options, open_env) = (saved_options.clone(), saved_env.clone());
    let open = move |_| {
        refused.set(None);
        options.set(open_options.clone().unwrap_or_default());
        env_text.set(open_env.clone());
        if let Some(d) = dialog.get() {
            let _ = d.show_modal();
        }
    };
    let keeps_options = saved_options.is_some();
    let unchanged = {
        let (saved_options, saved_env) = (saved_options.clone(), saved_env.clone());
        move || {
            env_text.with(|t| *t == saved_env)
                && options.with(|t| Some(t) == saved_options.as_ref())
        }
    };
    let save_id = id.clone();
    let save = move |_| {
        let options = keeps_options.then(|| options.get());
        refused.set(None);
        saving.set(Saving::Sent);
        actions.set_engine_settings(save_id.clone(), options, env_text.get());
    };
    let options_field = if keeps_options {
        view! {
            <label for=options_id.clone()>"Engine options (user_args), one per line"</label>
            <textarea
                id=options_id
                class="code text"
                rows=option_rows.to_string()
                spellcheck="false"
                placeholder="none set by hand, e.g. --threads 8"
                prop:value=move || options.get()
                on:input=move |ev| options.set(as_lines(event_target_value(&ev)))
            >
                {saved_options.clone().unwrap_or_default()}
            </textarea>
        }
        .into_any()
    } else {
        view! {
            <p class="muted small">
                "Engine options set by hand need a newer Strata: update Strata."
            </p>
        }
        .into_any()
    };
    view! {
        <button
            type="button"
            class="secondary"
            disabled=move || blocked.get()
            on:click=open
        >
            "Engine settings"
        </button>
        <dialog class="confirm wide engine-settings" node_ref=dialog aria-labelledby=labelled_by>
            <h2 id=title_id>{title}</h2>
            <div class="stack">
                <div>{options_field}</div>
                <div>
                    <label for=env_id.clone()>"Engine environment (env), one NAME=value per line"</label>
                    <textarea
                        id=env_id
                        class="code text"
                        rows=env_rows.to_string()
                        spellcheck="false"
                        placeholder="none set, e.g. STRATA_PIN_BY_NEED=1"
                        prop:value=move || env_text.get()
                        on:input=move |ev| env_text.set(env_as_lines(event_target_value(&ev)))
                    >
                        {saved_env.clone()}
                    </textarea>
                    <p class="muted small">
                        "Setup sets its own variables again when it runs. Variables whose name ends in KEY, TOKEN, SECRET or PASSWORD stay on the PC and do not show here."
                    </p>
                </div>
            </div>
            {started_line.map(|text| view! { <p class="muted small started-args">{text}</p> })}
            {preset_note}
            {expert
                .map(|profiles| {
                    view! {
                        <ExpertProfilesSection
                            id=id.clone()
                            active
                            at_risk
                            profiles
                            counts
                            actions
                            blocked
                            close=Callback::new(move |()| close())
                        />
                    }
                })}
            {active
                .then(|| {
                    view! {
                        <p class="muted">
                            "Strata restarts with them once no request is running. Requests wait meanwhile. If it does not start, the old ones come back."
                        </p>
                    }
                })}
            {move || refused.get().map(|e| view! { <p class="error" role="alert">{e}</p> })}
            <div class="actions">
                <button type="button" class="secondary" on:click=move |_| close()>
                    "Cancel"
                </button>
                <button
                    type="button"
                    disabled=move || blocked.get() || unchanged() || saving.get() != Saving::Idle
                    on:click=save
                >
                    {if active { "Save and restart" } else { "Save" }}
                </button>
            </div>
        </dialog>
    }
}

/// A profile job as the *Expert profiles* section sends it.
#[derive(Clone, Debug, Default, PartialEq)]
struct ExpertJob {
    /// `None`: the profile Strata ships.
    profile: Option<String>,
    learn: bool,
    new_profile: bool,
    delete: bool,
    tokens: Option<String>,
    minutes: Option<String>,
}

/// A profile job waiting for its confirmation inside the dialog.
#[derive(Clone, Debug, PartialEq)]
struct ExpertAsk {
    question: String,
    confirm: &'static str,
    job: ExpertJob,
}

/// The hint under *Learn new profile*, from Strata's docs.
const EXPERT_HINT: &str =
    "A profile learned from one kind of text speeds that kind up and can slow others.";
/// Strata's engine can answer wrongly with a learned expert profile and
/// one of these options; remove this once a Strata release fixes it.
const LEARNED_WARNING: &str = "With this Strata, a learned profile together with --adapt-async or \
     --expert-cache-per-layer can make the model answer wrongly on long prompts. If answers turn \
     into nonsense, use Standard or remove these options.";

/// Whether the model starts with an option that breaks learned expert
/// profiles: `--adapt-async` other than 0 or `--expert-cache-per-layer`, in
/// `started` (one entry per word) or the active preset's `settings` (one
/// option with its value per entry).
fn learned_profile_at_risk(started: &[String], settings: &[String]) -> bool {
    let started: Vec<&str> = started.iter().map(String::as_str).collect();
    breaks_learned_profiles(&started)
        || settings
            .iter()
            .any(|s| breaks_learned_profiles(&s.split_whitespace().collect::<Vec<_>>()))
}

/// Whether these engine option words hold such an option.
fn breaks_learned_profiles(words: &[&str]) -> bool {
    words.iter().enumerate().any(|(index, word)| {
        let (flag, value) = match word.split_once('=') {
            Some((flag, value)) => (flag, Some(value)),
            None => (*word, words.get(index + 1).copied()),
        };
        match flag {
            "--expert-cache-per-layer" => true,
            "--adapt-async" => value.is_some_and(|v| v.trim() != "0"),
            _ => false,
        }
    })
}

/// *Expert profiles* in *Engine settings*: the one Strata ships, the
/// learned ones with their state and buttons, and *Learn new profile*. A
/// job that restarts the active model asks first, inside the dialog.
#[component]
fn ExpertProfilesSection(
    id: String,
    active: bool,
    /// The model starts with an option that breaks learned expert profiles.
    at_risk: bool,
    profiles: ExpertProfiles,
    counts: Vec<ExpertCounts>,
    actions: Actions,
    blocked: Signal<bool>,
    close: Callback<()>,
) -> impl IntoView {
    let heading = view! { <h3>"Expert profiles"</h3> };
    if profiles.by_hand {
        return view! {
            <div class="expert-profiles">
                {heading}
                <p class="muted small">"Expert profile set by hand"</p>
            </div>
        }
        .into_any();
    }
    let name = RwSignal::new(String::new());
    let tokens = RwSignal::new("1000000".to_string());
    let minutes = RwSignal::new(String::new());
    let ask = RwSignal::new(None::<ExpertAsk>);
    let sending = RwSignal::new(Saving::Idle);
    let refused = RwSignal::new(None::<String>);
    Effect::new(move || {
        let pending = actions.start.pending().get();
        match sending.get() {
            Saving::Sent if pending => sending.set(Saving::Pending),
            Saving::Pending if !pending => {
                sending.set(Saving::Idle);
                match actions.start.value().get_untracked() {
                    Some(Err(e)) => refused.set(Some(error_text(&e))),
                    _ => close.run(()),
                }
            }
            _ => {}
        }
    });
    let model = StoredValue::new(id.clone());
    let send = move |job: ExpertJob| {
        refused.set(None);
        ask.set(None);
        sending.set(Saving::Sent);
        actions.expert_profile(model.get_value(), job);
    };
    // Asks first when the job restarts the running model or deletes.
    let restarts = if active {
        " Strata restarts once it is idle."
    } else {
        ""
    };
    let request = move |question: String, confirm: &'static str, job: ExpertJob, always: bool| {
        if active || always {
            ask.set(Some(ExpertAsk {
                question: format!("{question}{restarts}"),
                confirm,
                job,
            }));
        } else {
            send(job);
        }
    };
    let limits = move || {
        let field = |s: RwSignal<String>| Some(s.get()).filter(|t| !t.trim().is_empty());
        (field(tokens), field(minutes))
    };
    let learning = profiles.learning.then_some(()).and(profiles.active.clone());
    let row = |label: String, is_active: bool, state: Option<String>, buttons: AnyView| {
        view! {
            <li>
                <span class="strong">{label}</span>
                {is_active
                    .then(|| {
                        view! {
                            <span class="badge is-ok">
                                <span class="dot"></span>
                                "Active"
                            </span>
                        }
                    })}
                {state.map(|t| view! { <span class="muted small">{t}</span> })}
                <span class="expert-buttons">{buttons}</span>
            </li>
        }
    };
    let use_button = move |profile: Option<String>| {
        let label = profile.clone().unwrap_or_else(|| STANDARD_PROFILE.into());
        view! {
            <button
                type="button"
                class="secondary"
                disabled=move || blocked.get()
                on:click=move |_| {
                    request(
                        format!("Use the expert profile {label}?"),
                        "Use",
                        ExpertJob { profile: profile.clone(), ..ExpertJob::default() },
                        false,
                    )
                }
            >
                "Use"
            </button>
        }
    };
    let standard = row(
        STANDARD_PROFILE.into(),
        profiles.active.is_none(),
        Some("the profile Strata ships".into()),
        if profiles.active.is_some() {
            use_button(None).into_any()
        } else {
            ().into_any()
        },
    );
    let learned = profiles
        .profiles
        .iter()
        .map(|p| {
            let is_active = profiles.active.as_deref() == Some(p.name.as_str());
            let is_learning = learning.as_deref() == Some(p.name.as_str());
            let c = counts.iter().find(|c| c.profile == p.name);
            let state = if is_learning {
                let progress = c.map(crate::expert::progress_text);
                let mut text = match progress {
                    Some(progress) => format!("learning: {progress}"),
                    None => "learning".to_string(),
                };
                if profiles.held {
                    text.push_str(" (held for a benchmark)");
                }
                text
            } else if p.saved.is_none() {
                "never saved".to_string()
            } else {
                match c.filter(|c| c.total_tokens + c.tokens > 0 || c.total_secs + c.secs > 0) {
                    Some(c) => format!(
                        "learned from {}",
                        crate::expert::learned_text(
                            c.total_tokens + c.tokens,
                            c.total_secs + c.secs
                        )
                    ),
                    None => "learned".to_string(),
                }
            };
            let name = p.name.clone();
            let saved = p.saved.is_some();
            let use_it = (!is_active && saved).then(|| use_button(Some(name.clone())));
            let more = (!is_learning && saved).then(|| {
                let name = name.clone();
                view! {
                    <button
                        type="button"
                        class="secondary"
                        disabled=move || blocked.get()
                        on:click=move |_| {
                            let (tokens, minutes) = limits();
                            request(
                                format!("Learn more into {name} with the limits below?"),
                                "Learn more",
                                ExpertJob {
                                    profile: Some(name.clone()),
                                    learn: true,
                                    tokens,
                                    minutes,
                                    ..ExpertJob::default()
                                },
                                false,
                            )
                        }
                    >
                        "Learn more"
                    </button>
                }
            });
            let stop = is_learning.then(|| {
                let name = name.clone();
                view! {
                    <button
                        type="button"
                        class="secondary"
                        disabled=move || blocked.get()
                        on:click=move |_| {
                            request(
                                format!("Stop learning into {name}? It stays active."),
                                "Stop learning",
                                ExpertJob { profile: Some(name.clone()), ..ExpertJob::default() },
                                false,
                            )
                        }
                    >
                        "Stop learning"
                    </button>
                }
            });
            let delete = {
                let name = name.clone();
                let what = if is_active {
                    format!("Delete the expert profile {name}? The model goes back to Standard.")
                } else {
                    format!("Delete the expert profile {name}?")
                };
                view! {
                    <button
                        type="button"
                        class="ghost-danger"
                        disabled=move || blocked.get()
                        on:click=move |_| {
                            request(
                                what.clone(),
                                "Delete",
                                ExpertJob {
                                    profile: Some(name.clone()),
                                    delete: true,
                                    ..ExpertJob::default()
                                },
                                true,
                            )
                        }
                    >
                        "Delete"
                    </button>
                }
            };
            row(
                p.name.clone(),
                is_active,
                Some(state),
                view! { {use_it}{more}{stop}{delete} }.into_any(),
            )
        })
        .collect_view();
    let (name_id, tokens_id, minutes_id) = (
        format!("{id}-expert-name"),
        format!("{id}-expert-tokens"),
        format!("{id}-expert-minutes"),
    );
    let learn_new = move |_| {
        let (tokens, minutes) = limits();
        let profile = name.get().trim().to_string();
        request(
            format!("Learn the new expert profile {profile}? The model uses it at once."),
            "Learn",
            ExpertJob {
                profile: Some(profile),
                learn: true,
                new_profile: true,
                tokens,
                minutes,
                ..ExpertJob::default()
            },
            false,
        )
    };
    view! {
        <div class="expert-profiles">
            {heading}
            {at_risk.then(|| view! { <p class="warning">{LEARNED_WARNING}</p> })}
            <ul class="expert-list">{standard}{learned}</ul>
            <div class="expert-new">
                <div>
                    <label for=name_id.clone()>"Name"</label>
                    <input
                        id=name_id
                        type="text"
                        maxlength="40"
                        placeholder="e.g. coding"
                        prop:value=move || name.get()
                        on:input=move |ev| name.set(event_target_value(&ev))
                    />
                </div>
                <div>
                    <label for=tokens_id.clone()>"Tokens"</label>
                    <input
                        id=tokens_id
                        type="text"
                        inputmode="numeric"
                        placeholder="no limit"
                        prop:value=move || tokens.get()
                        on:input=move |ev| tokens.set(event_target_value(&ev))
                    />
                </div>
                <div>
                    <label for=minutes_id.clone()>"Minutes"</label>
                    <input
                        id=minutes_id
                        type="text"
                        inputmode="numeric"
                        placeholder="no limit"
                        prop:value=move || minutes.get()
                        on:input=move |ev| minutes.set(event_target_value(&ev))
                    />
                </div>
                <button
                    type="button"
                    class="secondary"
                    disabled=move || blocked.get() || name.with(|n| n.trim().is_empty())
                    on:click=learn_new
                >
                    "Learn new profile"
                </button>
            </div>
            <p class="muted small">
                {EXPERT_HINT}
                " Learning ends at the first limit reached; Learn more takes the limits above."
            </p>
            {move || {
                ask.get()
                    .map(|a| {
                        let job = a.job.clone();
                        view! {
                            <div class="expert-ask" role="alertdialog">
                                <p>{a.question}</p>
                                <div class="actions">
                                    <button
                                        type="button"
                                        class="secondary"
                                        on:click=move |_| ask.set(None)
                                    >
                                        "Cancel"
                                    </button>
                                    <button
                                        type="button"
                                        on:click=move |_| send(job.clone())
                                    >
                                        {a.confirm}
                                    </button>
                                </div>
                            </div>
                        }
                    })
            }}
            {move || refused.get().map(|e| view! { <p class="error" role="alert">{e}</p> })}
        </div>
    }
    .into_any()
}

/// Where a save of *Engine settings* is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Saving {
    Idle,
    Sent,
    Pending,
}

/// The engine environment as its field holds it: one `NAME=value` per line.
fn env_lines(env: &BTreeMap<String, String>) -> String {
    env.iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The environment field's text, a pasted JSON object of strings turned
/// into lines.
fn env_as_lines(text: String) -> String {
    if !text.trim_start().starts_with('{') {
        return text;
    }
    match serde_json::from_str::<BTreeMap<String, String>>(&text) {
        Ok(env) => env_lines(&env),
        Err(_) => text,
    }
}

/// The field's text, a pasted JSON list of strings turned into lines.
fn as_lines(text: String) -> String {
    if !text.trim_start().starts_with('[') {
        return text;
    }
    match serde_json::from_str::<Vec<String>>(&text) {
        Ok(args) => option_lines(&args, '\n'),
        Err(_) => text,
    }
}

/// Whether Strata starts the model with this preset, so that it wins over
/// the run config: active, and not set aside after a new graphics card or
/// model file (see [`preset_text`]).
fn applied(preset: &StrataPreset) -> bool {
    preset.active && preset.state != Some(PresetState::Hard)
}

/// Args with each option and its values, options apart by `between`; a
/// value that is empty or holds a space or a quote is quoted.
fn option_lines(args: &[String], between: char) -> String {
    let mut out = String::new();
    for arg in args {
        if arg.starts_with("--") {
            if !out.is_empty() {
                out.push(between);
            }
        } else if !out.is_empty() {
            out.push(' ');
        }
        if arg.is_empty() || arg.contains(char::is_whitespace) || arg.contains('"') {
            out.push('"');
            out.push_str(&arg.replace('\\', "\\\\").replace('"', "\\\""));
            out.push('"');
        } else {
            out.push_str(arg);
        }
    }
    out
}

/// The optimization prompt of one model: a button, and a dialog with the
/// text and *Copy*. Asked for when opened, so it is never older than the
/// proxy's data; works while a job runs and while the PC sleeps.
#[component]
fn OptimizationPrompt(model: String) -> impl IntoView {
    let dialog = NodeRef::<Dialog>::new();
    let fetch = ServerAction::<GetOptimizationPrompt>::new();
    let title_id = format!("prompt-title-{model}");
    let labelled_by = title_id.clone();
    let text_id = format!("prompt-{model}");
    let title = format!("Optimization prompt for {model}");
    let open = move |_| {
        fetch.dispatch(GetOptimizationPrompt {
            model: model.clone(),
        });
        if let Some(d) = dialog.get() {
            let _ = d.show_modal();
        }
    };
    let body = move || {
        if fetch.pending().get() {
            return view! { <p class="hint">"Loading …"</p> }.into_any();
        }
        match fetch.value().get() {
            None => ().into_any(),
            Some(Ok(text)) => {
                view! { <CopyText id=text_id.clone() label="Prompt" text /> }.into_any()
            }
            Some(Err(e)) => view! { <p class="error" role="alert">{error_text(&e)}</p> }.into_any(),
        }
    };
    view! {
        <button type="button" class="secondary" on:click=open>
            "Optimization prompt"
        </button>
        <dialog class="confirm wide" node_ref=dialog aria-labelledby=labelled_by>
            <h2 id=title_id>{title}</h2>
            <p class="muted">
                "Paste it into an AI chat to get faster settings for this model on your PC. "
                "It holds no keys, paths or addresses."
            </p>
            {body}
            <div class="actions">
                <button
                    type="button"
                    class="secondary"
                    on:click=move |_| {
                        if let Some(d) = dialog.get() {
                            d.close();
                        }
                    }
                >
                    "Close"
                </button>
            </div>
        </dialog>
    }
}

/// `Last tune (quick, coding): 31.2 → 35.1 tok/s with --kv-grow; not applied`.
fn last_tune_text(tune: &StrataTune) -> String {
    let mode = match tune.mode {
        TuneMode::Quick => "quick",
        TuneMode::Thorough => "thorough",
    };
    let usage = match tune.usage {
        TuneUse::Coding => "coding",
        TuneUse::Chat => "chat",
    };
    let found = match (tune.code.as_str(), tune.base_tps, tune.tuned_tps) {
        ("faster", Some(base), Some(tuned)) if tune.changed.is_empty() => {
            format!("{base:.1} → {tuned:.1} tok/s")
        }
        ("faster", Some(base), Some(tuned)) => format!(
            "{base:.1} → {tuned:.1} tok/s with {}",
            tune.changed.join(", ")
        ),
        ("already_fastest", ..) => "your current settings are already the fastest".into(),
        _ => tune
            .message
            .clone()
            .unwrap_or_else(|| format!("no result ({})", tune.code)),
    };
    format!("Last tune ({mode}, {usage}): {found}")
}

/// The model's preset line: the preset Strata starts it with and Strata's
/// verdict on it, one that waits for *Apply*, or none for its context.
fn preset_text(presets: &StrataPresets) -> Option<String> {
    let Some(preset) = &presets.latest else {
        return presets
            .other_context
            .then(|| "No tuning for this context".into());
    };
    let name = match preset.gain_pct {
        Some(gain) => format!("{} (+{gain:.0}%)", preset.name),
        None => preset.name.clone(),
    };
    let reasons = preset.reasons.join(", ");
    Some(match (preset.active, preset.state) {
        (false, _) => format!("Preset {name}: not applied"),
        (true, Some(PresetState::Hard)) => {
            format!("Preset {name}: not applied, because {reasons}; tune again")
        }
        (true, Some(PresetState::Soft)) => {
            format!("Preset {name}: active; re-check offered, because {reasons}")
        }
        (true, _) => format!("Preset {name}: active"),
    })
}

/// *Apply* for a preset that is not active, *Undo* for the active one;
/// either restarts Strata when the model is the one running.
#[component]
fn PresetButton(
    model: String,
    preset: StrataPreset,
    actions: Actions,
    blocked: Signal<bool>,
) -> impl IntoView {
    let undo = preset.active;
    let question = if undo {
        Question {
            title: format!("Undo the preset for {model}?"),
            text: format!(
                "Strata goes back to the settings it ran {model} with before \"{}\". \
                 If {model} is running, Strata restarts.",
                preset.name
            ),
            confirm: "Undo",
            danger: false,
        }
    } else {
        Question {
            title: format!("Apply the preset for {model}?"),
            text: format!(
                "Strata starts {model} with the tuned settings of \"{}\"; Undo brings the \
                 old ones back. If {model} is running, Strata restarts.",
                preset.name
            ),
            confirm: "Apply",
            danger: false,
        }
    };
    let confirm = expect_context::<Confirm>();
    let id = preset.id;
    view! {
        <button
            type="button"
            class="secondary"
            disabled=move || blocked.get()
            on:click=move |_| {
                let (model, id) = (model.clone(), id.clone());
                confirm.ask(question.clone(), move || actions.preset(model.clone(), id.clone(), undo));
            }
        >
            {if undo { "Undo preset" } else { "Apply preset" }}
        </button>
    }
}

/// *Turn off* for the active preset: Strata goes back to its standard
/// settings, the preset stays saved; restarts Strata when the model runs.
#[component]
fn PresetOff(
    model: String,
    preset: StrataPreset,
    actions: Actions,
    blocked: Signal<bool>,
) -> impl IntoView {
    let question = Question {
        title: format!("Turn the preset off for {model}?"),
        text: format!(
            "Strata starts {model} with its standard settings again; \"{}\" stays saved \
             and can be applied later. If {model} is running, Strata restarts.",
            preset.name
        ),
        confirm: "Turn off",
        danger: false,
    };
    let confirm = expect_context::<Confirm>();
    view! {
        <button
            type="button"
            class="secondary"
            disabled=move || blocked.get()
            on:click=move |_| {
                let model = model.clone();
                confirm.ask(question.clone(), move || actions.preset_off(model.clone()));
            }
        >
            "Turn off preset"
        </button>
    }
}

/// *Tune* for one model: a dialog with how long and for what, then Strata's
/// tuner runs as a job with its progress above. Nothing it finds is applied.
#[component]
fn Tune(model: String, actions: Actions, blocked: Signal<bool>) -> impl IntoView {
    let dialog = NodeRef::<Dialog>::new();
    let mode = RwSignal::new(TuneMode::Quick);
    let usage = RwSignal::new(TuneUse::Coding);
    let title_id = format!("tune-title-{model}");
    let labelled_by = title_id.clone();
    let mode_id = format!("tune-mode-{model}");
    let use_id = format!("tune-use-{model}");
    let title = format!("Tune {model}");
    let close = move || {
        if let Some(d) = dialog.get() {
            d.close();
        }
    };
    let start = move |_| {
        actions.tune(model.clone(), mode.get(), usage.get());
        close();
    };
    view! {
        <button
            type="button"
            class="secondary"
            disabled=move || blocked.get()
            on:click=move |_| {
                if let Some(d) = dialog.get() {
                    let _ = d.show_modal();
                }
            }
        >
            "Tune"
        </button>
        <dialog class="confirm" node_ref=dialog aria-labelledby=labelled_by>
            <h2 id=title_id>{title}</h2>
            <p class="muted">
                "Strata measures settings for this model on your PC and keeps the fastest. "
                "It never tries settings that change answers. Strata is off while it runs; "
                "requests get \"Strata is tuning\" until it ends. Nothing is applied on its own."
            </p>
            <div class="stack">
                <div>
                    <label for=mode_id.clone()>"How long"</label>
                    <select
                        id=mode_id
                        on:change=move |ev| {
                            mode.set(
                                if event_target_value(&ev) == "thorough" {
                                    TuneMode::Thorough
                                } else {
                                    TuneMode::Quick
                                },
                            )
                        }
                    >
                        <option value="quick" selected>"Quick (about 20 min)"</option>
                        <option value="thorough">"Thorough (up to 2 hours)"</option>
                    </select>
                </div>
                <div>
                    <label for=use_id.clone()>"For"</label>
                    <select
                        id=use_id
                        on:change=move |ev| {
                            usage.set(
                                if event_target_value(&ev) == "chat" {
                                    TuneUse::Chat
                                } else {
                                    TuneUse::Coding
                                },
                            )
                        }
                    >
                        <option value="coding" selected>"Coding (long prompts count too)"</option>
                        <option value="chat">"Chat (answer speed only)"</option>
                    </select>
                </div>
            </div>
            <div class="actions">
                <button type="button" class="secondary" on:click=move |_| close()>
                    "Cancel"
                </button>
                <button type="button" disabled=move || blocked.get() on:click=start>
                    "Start tuning"
                </button>
            </div>
        </dialog>
    }
}

/// What a request without sampling fields gets, with and without thinking.
fn sampling_lines(sampling: &StrataSampling) -> impl IntoView + use<> {
    if sampling.support == SamplingSupport::None {
        return view! {
            <p class="muted small">"This Strata version ignores sampling; update it."</p>
        }
        .into_any();
    }
    let line = |label: &str, fields: &[SamplingField]| {
        let text = if fields.is_empty() {
            "greedy".to_string()
        } else {
            fields
                .iter()
                .map(sampling_text)
                .collect::<Vec<_>>()
                .join(" · ")
        };
        view! { <p class="muted small">{format!("{label}: {text}")}</p> }
    };
    view! {
        {line("With thinking", &sampling.thinking)}
        {line("Without thinking", &sampling.instruct)}
    }
    .into_any()
}

/// `temperature 0.6 (config)`; a value from the model card is unmarked.
fn sampling_text(field: &SamplingField) -> String {
    let source = match field.source {
        SamplingSource::ModelCard => "",
        SamplingSource::Config => " (config)",
        SamplingSource::ChatSettings => " (Chat settings)",
    };
    format!("{} {}{source}", field.name, field.value)
}

/// Picks another context for an installed model.
#[component]
fn ContextSwitch(
    id: String,
    /// Strata restarts with it: that is asked first.
    active: bool,
    current: u32,
    /// The contexts it offers.
    contexts: Vec<u32>,
    default_context: u32,
    actions: Actions,
    blocked: Signal<bool>,
) -> impl IntoView {
    let first = if contexts.contains(&current) {
        current
    } else {
        default_context
    };
    let choice = RwSignal::new(first);
    let options = contexts
        .iter()
        .map(|&c| {
            let mut text = format!("{}K tokens", c / 1024);
            match (c == current, c == default_context) {
                (true, true) => text.push_str(" (current, recommended)"),
                (true, false) => text.push_str(" (current)"),
                (false, true) => text.push_str(" (recommended)"),
                (false, false) => {}
            }
            view! {
                <option value=c.to_string() selected=move || choice.get() == c>
                    {text}
                </option>
            }
        })
        .collect_view();
    let picker = format!("{id}-new-context");
    let confirm = expect_context::<Confirm>();
    let change = move |_| {
        let (id, context) = (id.clone(), choice.get());
        if !active {
            actions.set_context(id, context);
            return;
        }
        let question = Question {
            title: format!("Change the context of {id} to {}K tokens?", context / 1024),
            text: "Strata restarts with it once no request is running. Requests wait meanwhile."
                .into(),
            confirm: "Change context",
            danger: false,
        };
        confirm.ask(question, move || actions.set_context(id.clone(), context));
    };
    view! {
        <div class="inline-form">
            <label for=picker.clone() class="muted small">
                "Context"
            </label>
            <select
                id=picker
                on:change=move |ev| {
                    if let Ok(c) = event_target_value(&ev).parse() {
                        choice.set(c);
                    }
                }
            >
                {options}
            </select>
            <button
                type="button"
                class="secondary"
                disabled=move || blocked.get() || choice.get() == current
                on:click=change
            >
                "Change context"
            </button>
        </div>
    }
}

#[component]
fn Version(
    info: StrataInfo,
    update: Option<StrataUpdate>,
    /// The PC sleeps: the update wakes it first.
    asleep: bool,
    actions: Actions,
    blocked: Signal<bool>,
) -> impl IntoView {
    let confirm = expect_context::<Confirm>();
    let text = if asleep {
        "The PC wakes up first. Strata then restarts with the new version and cannot answer requests for a moment."
    } else {
        "Strata restarts with the new version and cannot answer requests for a moment."
    };
    let version = info
        .version
        .clone()
        .unwrap_or_else(|| "unknown".to_string());
    let (badge, class) = match info.update_available {
        Some(true) => ("Update available", "badge is-warn"),
        Some(false) => ("Up to date", "badge is-ok"),
        None => ("Not known", "badge is-idle"),
    };
    view! {
        <section class="card">
            <div class="card-head">
                <h2>"Version"</h2>
                <span class=class>
                    <span class="dot"></span>
                    {badge}
                </span>
            </div>
            <dl class="facts">
                <dt>"Installed"</dt>
                <dd>{version}</dd>
            </dl>
            {update
                .filter(|_| info.update_available == Some(true))
                .map(|update| view! { <Changes update actions blocked /> })}
            <div class="actions">
                <button
                    type="button"
                    disabled=move || blocked.get()
                    on:click=move |_| {
                        confirm
                            .ask(
                                Question {
                                    title: "Update Strata?".into(),
                                    text: text.into(),
                                    confirm: "Update Strata",
                                    danger: false,
                                },
                                move || actions.job(StrataJobKind::Update),
                            );
                    }
                >
                    "Update Strata"
                </button>
            </div>
        </section>
        <TerminalSwitch info=info asleep actions blocked />
    }
}

/// The way from the old Strata folder to the Strata Terminal: the switch
/// while Strata runs from the old folder, then removing the old folder
/// once the Terminal's Strata has served. Nothing once that is done.
#[component]
fn TerminalSwitch(
    info: StrataInfo,
    /// The PC sleeps: the job wakes it first.
    asleep: bool,
    actions: Actions,
    blocked: Signal<bool>,
) -> impl IntoView {
    if !info.old_strata_folder {
        return None;
    }
    let confirm = expect_context::<Confirm>();
    let wakes = if asleep {
        "The PC wakes up first. "
    } else {
        ""
    };
    let on_terminal = info.install == Some(StrataInstall::Terminal);
    let (text, button, question, kind) = if info.install == Some(StrataInstall::Source) {
        let model = info
            .models
            .iter()
            .find(|m| m.active)
            .map_or("the active model".to_string(), |m| m.id.clone());
        (
            "Strata runs from the old Strata folder. Strata itself now installs and runs through the Strata Terminal.",
            "Switch to Strata Terminal",
            Question {
                title: "Switch to the Strata Terminal?".into(),
                text: format!(
                    "{wakes}The PC service installs the Strata Terminal and takes over {model} with its context, speed projection and sampling; model files already in the Strata data folder are not downloaded again. Strata cannot answer requests while it restarts. If the switch fails, the old Strata folder serves again."
                ),
                confirm: "Switch to Strata Terminal",
                danger: false,
            },
            StrataJobKind::SwitchToTerminal,
        )
    } else if on_terminal && info.terminal_served {
        (
            "Strata runs on the Strata Terminal. The old Strata folder is no longer needed.",
            "Remove old Strata folder",
            Question {
                title: "Remove the old Strata folder?".into(),
                text: format!(
                    "{wakes}The PC service deletes the old Strata folder. The Strata data folder with the models stays."
                ),
                confirm: "Remove old Strata folder",
                danger: true,
            },
            StrataJobKind::RemoveOldStrataFolder,
        )
    } else {
        return None;
    };
    let class = if question.danger { "ghost-danger" } else { "" };
    Some(view! {
        <section class="card">
            <h2>"Strata Terminal"</h2>
            <p class="muted">{text}</p>
            <div class="actions">
                <button
                    type="button"
                    class=class
                    disabled=move || blocked.get()
                    on:click=move |_| confirm.ask(question.clone(), move || actions.job(kind))
                >
                    {button}
                </button>
            </div>
        </section>
    })
}

/// How often the card asks again while a code benchmark runs.
#[cfg(feature = "hydrate")]
const CODE_BENCH_POLL: std::time::Duration = std::time::Duration::from_secs(3);

/// One suite of the code benchmark: start, progress and each model's last
/// result. Both cards share the code, so they read and act alike.
#[component]
fn CodeBenchCard(suite: CodeBenchSuite) -> impl IntoView {
    let start = ServerAction::<StartCodeBench>::new();
    let start_all = ServerAction::<StartCodeBenchAll>::new();
    let cancel = ServerAction::<CancelCodeBench>::new();
    let area = expect_context::<Area>();
    let actions = area.actions;
    let tick = RwSignal::new(0u32);
    // The job end the card last fetched for. A Strata job that installs or
    // removes a model changes which models are installed, so its end asks
    // for the model report again; a poll, where only the tick moved, keeps
    // the proxy's last report instead of making the PC service rescan its
    // model store every few seconds.
    let fetched_job = RwSignal::new(None::<u32>);
    let page = Resource::new(
        move || {
            let job_ended = area.job_ended.get();
            let fresh = fetched_job.get_untracked() != Some(job_ended);
            fetched_job.set(Some(job_ended));
            (
                tick.get(),
                start.version().get(),
                start_all.version().get(),
                cancel.version().get(),
                actions.delete_run.version().get(),
                actions.delete_model.version().get(),
                job_ended,
                fresh,
            )
        },
        move |(_, _, _, _, _, _, _, fresh)| async move { get_code_bench(suite, fresh).await },
    );
    let running = Memo::new(move |_| {
        page.get().and_then(|p| p.ok()).is_some_and(|p| {
            // A run over all models stays live while it goes, so a task
            // between two models still shows as running.
            p.all.is_some()
                || p.run
                    .as_ref()
                    .is_some_and(|r| r.state == CodeBenchState::Running)
        })
    });
    #[cfg(feature = "hydrate")]
    {
        let ticker = set_interval_with_handle(
            move || {
                if running.get_untracked() {
                    tick.update(|n| *n += 1);
                }
            },
            CODE_BENCH_POLL,
        )
        .ok();
        on_cleanup(move || {
            if let Some(t) = ticker {
                t.clear();
            }
        });
    }
    let confirm = expect_context::<Confirm>();
    let run = move |tasks: usize, minutes: u64| {
        confirm.ask(
            Question {
                title: match suite {
                    CodeBenchSuite::Code => "Run the code benchmark?",
                    CodeBenchSuite::Extended => "Run the extended benchmark?",
                }
                .into(),
                text: format!(
                    "The active model solves {} with opencode, at most {} in all. The PC wakes with the first request; other requests keep working meanwhile.",
                    tasks_text(tasks),
                    hours_text(minutes)
                ),
                confirm: run_label(suite),
                danger: false,
            },
            move || {
                start.dispatch(StartCodeBench { suite });
            },
        );
    };
    let run_all = move |models: usize, tasks: usize, minutes: u64| {
        confirm.ask(
            Question {
                title: "Benchmark all models?".into(),
                text: format!(
                    "{models} models, {} each, at most {} per model and {} in all. Requests of other clients wait until the run ends, at most as long as for a wake-up, and then fail. The model active before the run comes back at the end.",
                    tasks_text(tasks),
                    hours_text(minutes),
                    hours_text(models as u64 * minutes),
                ),
                confirm: "Benchmark all models",
                danger: false,
            },
            move || {
                start_all.dispatch(StartCodeBenchAll { suite });
            },
        );
    };
    view! {
        <section class="card" data-bench=suite.data()>
            <h2>{suite.title()}</h2>
            <p class="muted small">
                {match suite {
                    CodeBenchSuite::Code => "The active model solves three Python tasks and a real feature of this repo in Rust with opencode in the code-bench container on the NAS. Hidden tests score what it leaves.",
                    CodeBenchSuite::Extended => "The active model solves heavier tasks, such as projects built from a written spec (a bookmarks service, an access-log analyser, a caching reverse proxy or a cron tool), with opencode in the code-bench container on the NAS. Hidden tests check what it leaves.",
                }}
            </p>
            {action_error(start.value())}
            {action_error(start_all.value())}
            {action_error(cancel.value())}
            <Transition>
                {move || Suspend::new(async move {
                    match page.await {
                        Err(e) => view! { <p class="error">{error_text(&e)}</p> }.into_any(),
                        Ok(p) => {
                            let problem = p
                                .problem
                                .clone()
                                .map(|text| view! { <p class="warning" role="status">{text}</p> });
                            let blocked = p.problem.is_some();
                            let all = p.all.clone();
                            // While a model loads there is no run to cancel
                            // below, so the run over all models has its own.
                            let between = p
                                .run
                                .as_ref()
                                .is_none_or(|r| r.state != CodeBenchState::Running);
                            let progress = all.map(|a| {
                                let cancel_all = between.then(|| view! {
                                    <div class="actions">
                                        <button
                                            type="button"
                                            class="secondary"
                                            disabled=move || cancel.pending().get()
                                            on:click=move |_| {
                                                confirm
                                                    .ask(
                                                        Question {
                                                            title: format!("Cancel {}?", cancel_title(suite)),
                                                            text: "The models still to come do not start. The finished results stay and the model active before the run comes back."
                                                                .into(),
                                                            confirm: "Cancel",
                                                            danger: true,
                                                        },
                                                        move || {
                                                            cancel.dispatch(CancelCodeBench { suite });
                                                        },
                                                    );
                                            }
                                        >
                                            "Cancel"
                                        </button>
                                    </div>
                                });
                                view! {
                                    <div class="job" role="status">
                                        <p class="strong">{if a.task == 0 {
                                            format!("Model {} of {} · loading", a.model, a.models)
                                        } else {
                                            format!(
                                                "Model {} of {} · task {} of {}",
                                                a.model, a.models, a.task, a.tasks
                                            )
                                        }}</p>
                                        <p class="muted small">{format!(
                                            "The model active before the run, {}, comes back at the end.", a.restore
                                        )}</p>
                                        {cancel_all}
                                    </div>
                                }
                            });
                            let in_all = p.all.is_some();
                            let current = p
                                .run
                                .clone()
                                .map(|r| view! { <CodeBenchCurrent run=r cancel suite in_all /> });
                            let results = code_table(p.history.clone(), p.tasks.clone(), actions, suite);
                            let models = p.models;
                            let tasks = p.tasks.len();
                            // The limits of one model's run, all tasks running out of time.
                            let minutes = p
                                .tasks
                                .iter()
                                .map(|t| t.limit_secs)
                                .sum::<u64>()
                                .div_ceil(60)
                                .max(1);
                            let button = run_label(suite);
                            view! {
                                {problem}
                                {progress}
                                {current}
                                {results}
                                <div class="actions">
                                    <button
                                        type="button"
                                        class="secondary"
                                        disabled=move || {
                                            blocked || running.get() || start.pending().get()
                                        }
                                        on:click=move |_| run(tasks, minutes)
                                    >
                                        {button}
                                    </button>
                                    <button
                                        type="button"
                                        class="secondary"
                                        disabled=move || {
                                            blocked
                                                || running.get()
                                                || start_all.pending().get()
                                                || models < 2
                                        }
                                        on:click=move |_| run_all(models, tasks, minutes)
                                    >
                                        "Benchmark all models"
                                    </button>
                                </div>
                            }
                                .into_any()
                        }
                    }
                })}
            </Transition>
        </section>
    }
}

/// The button that starts one run: "Run code benchmark", "Run extended
/// benchmark".
fn run_label(suite: CodeBenchSuite) -> &'static str {
    match suite {
        CodeBenchSuite::Code => "Run code benchmark",
        CodeBenchSuite::Extended => "Run extended benchmark",
    }
}

/// What a cancel names: "the code benchmark", "the extended code benchmark".
fn cancel_title(suite: CodeBenchSuite) -> &'static str {
    match suite {
        CodeBenchSuite::Code => "the code benchmark",
        CodeBenchSuite::Extended => "the extended code benchmark",
    }
}

/// `1` → `1 task`, `4` → `4 tasks`.
fn tasks_text(tasks: usize) -> String {
    if tasks == 1 {
        "1 task".to_string()
    } else {
        format!("{tasks} tasks")
    }
}

/// `90` → `1:30 h`, `45` → `45 min`.
fn hours_text(minutes: u64) -> String {
    if minutes < 60 {
        format!("{minutes} min")
    } else {
        format!("{}:{:02} h", minutes / 60, minutes % 60)
    }
}

/// The tasks' scores and seconds in total.
fn run_totals(run: &CodeBenchRun) -> (u32, f64) {
    (
        run.score(),
        run.tasks.iter().filter_map(|t| t.total_secs).sum(),
    )
}

/// `754.2` → `12:34 min`, `42.5` → `43 s`.
fn duration_text(secs: f64) -> String {
    let secs = secs.round() as u64;
    if secs < 60 {
        format!("{secs} s")
    } else {
        format!("{}:{:02} min", secs / 60, secs % 60)
    }
}

/// The running run, or the last one that ended without a result.
#[component]
fn CodeBenchCurrent(
    run: CodeBenchRun,
    cancel: ServerAction<CancelCodeBench>,
    suite: CodeBenchSuite,
    /// Part of a run over all models: Cancel stops the models still to come too.
    in_all: bool,
) -> impl IntoView {
    let confirm = expect_context::<Confirm>();
    match run.state {
        CodeBenchState::Running => {
            let at = run
                .tasks
                .iter()
                .position(|t| t.state == "running")
                .unwrap_or(0);
            let task = run.tasks.get(at).cloned();
            let mut figures = vec![format!("Task {} of {}", at + 1, run.tasks.len())];
            if let Some(t) = &task {
                figures.push(t.title.clone());
                figures.push(format!("{} model steps", t.steps));
                if let Some(secs) = t.total_secs {
                    figures.push(duration_text(secs));
                }
            }
            view! {
                <div class="job" role="status">
                    <p class="strong">{format!("Running with {}", run.model)}</p>
                    <p class="hint">{figures.join(" · ")}</p>
                    <div class="actions">
                        <button
                            type="button"
                            class="secondary"
                            disabled=move || cancel.pending().get()
                            on:click=move |_| {
                                confirm
                                    .ask(
                                        Question {
                                            title: format!("Cancel {}?", cancel_title(suite)),
                                            text: if in_all {
                                                "The task that runs now ends, the other tasks and models do not start. The finished results stay and the model active before the run comes back."
                                            } else {
                                                "The task that runs now ends, the others do not start."
                                            }
                                            .into(),
                                            confirm: "Cancel",
                                            danger: true,
                                        },
                                        move || {
                                            cancel.dispatch(CancelCodeBench { suite });
                                        },
                                    );
                            }
                        >
                            {match suite {
                                CodeBenchSuite::Code => "Cancel code benchmark",
                                CodeBenchSuite::Extended => "Cancel extended benchmark",
                            }}
                        </button>
                    </div>
                </div>
            }
                .into_any()
        }
        CodeBenchState::Cancelled => view! {
            <p class="hint">{format!("The last run with {} was cancelled.", run.model)}</p>
        }
        .into_any(),
        // A done run is among the results.
        CodeBenchState::Done => ().into_any(),
        CodeBenchState::Failed => {
            let why = run
                .error
                .clone()
                .unwrap_or_else(|| "no reason given".into());
            view! {
                <p class="error">{format!("The last run with {} failed: {why}", run.model)}</p>
            }
            .into_any()
        }
    }
}

/// The run a model's row in the code table shows: its latest finished one.
fn latest_code(model: &CodeBenchModelRuns) -> Option<&CodeBenchRun> {
    model.runs.iter().find(|r| r.state == CodeBenchState::Done)
}

/// The judge model of the newest graded run of the table, so a run another
/// judge graded is marked as not comparable with it.
fn newest_judge(history: &[CodeBenchModelRuns]) -> Option<String> {
    history
        .iter()
        .flat_map(|m| m.runs.iter())
        .filter(|r| r.quality().is_some())
        .max_by_key(|r| r.ended.unwrap_or(r.started))
        .and_then(|r| r.judge_model.clone())
}

/// The code benchmark as a table: each model's latest result, best first,
/// and its other runs once opened.
fn code_table(
    history: Vec<CodeBenchModelRuns>,
    tasks: Vec<CodeBenchTaskInfo>,
    actions: Actions,
    suite: CodeBenchSuite,
) -> AnyView {
    if history.is_empty() {
        let empty = match suite {
            CodeBenchSuite::Code => "No code benchmark has run yet.",
            CodeBenchSuite::Extended => "No extended code benchmark has run yet.",
        };
        return view! { <p>{empty}</p> }.into_any();
    }
    let heads = tasks
        .iter()
        .map(|t| view! { <th scope="col" class="task-col">{t.title.clone()}</th> })
        .collect_view();
    // Sorted by the proxy: tests passed, then quality, then time.
    let judge = newest_judge(&history);
    let rows = history
        .into_iter()
        .map(|m| {
            view! {
                <CodeModel runs=m tasks=tasks.clone() actions suite newest_judge=judge.clone() />
            }
        })
        .collect_view();
    view! {
        <div class="table-scroll bench-table">
            <table>
                <thead>
                    <tr>
                        <th scope="col">"Model"</th>
                        <th scope="col">"Tests"</th>
                        <th scope="col">"Quality"</th>
                        {heads}
                        <th scope="col">"Time"</th>
                        <th scope="col">"Output tokens"</th>
                        <th scope="col">"tok/s"</th>
                        <th scope="col">"Date"</th>
                        <th scope="col"><span class="visually-hidden">"Actions"</span></th>
                    </tr>
                </thead>
                {rows}
            </table>
        </div>
        <p class="muted small">"Click a model for its earlier runs."</p>
        {actions.delete_error(BenchmarkKind::from(suite))}
    }
    .into_any()
}

/// A model in the code table: its row with the latest result, and its
/// other runs once opened.
#[component]
fn CodeModel(
    runs: CodeBenchModelRuns,
    tasks: Vec<CodeBenchTaskInfo>,
    actions: Actions,
    suite: CodeBenchSuite,
    newest_judge: Option<String>,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let shown = latest_code(&runs).cloned();
    // A model whose runs all failed shows the newest failure.
    let head_run = shown.clone().or_else(|| runs.runs.first().cloned());
    let others: Vec<CodeBenchRun> = runs
        .runs
        .iter()
        .filter(|r| head_run.as_ref().is_none_or(|h| h.id != r.id))
        .cloned()
        .collect();
    let failed_since = shown.is_some()
        && runs
            .runs
            .first()
            .is_some_and(|r| r.state != CodeBenchState::Done);
    let name = if others.is_empty() {
        view! { <span class="strong">{runs.model.clone()}</span> }.into_any()
    } else {
        let model = runs.model.clone();
        view! {
            <button
                type="button"
                class="link"
                aria-expanded=move || open.get().to_string()
                on:click=move |_| open.update(|o| *o = !*o)
            >
                {move || if open.get() { "▾ " } else { "▸ " }}
                {model.clone()}
            </button>
        }
        .into_any()
    };
    let delete_all = (!runs.installed).then(|| {
        actions.delete_model_button(BenchmarkKind::from(suite), &runs.model, runs.runs.len())
    });
    let badges = view! {
        {(!runs.installed).then(|| view! { <span class="muted small">"Not installed"</span> })}
        {failed_since.then(|| view! { <span class="error small">"Last run failed"</span> })}
        {delete_all}
    }
    .into_any();
    let head = head_run.map(|run| {
        view! {
            <CodeCells
                run
                tasks=tasks.clone()
                actions
                suite
                head=Some((name, badges))
                newest_judge=newest_judge.clone()
            />
        }
    });
    let rest = move || {
        open.get().then(|| {
            others
                .iter()
                .cloned()
                .map(|run| {
                    view! {
                        <CodeCells
                            run
                            tasks=tasks.clone()
                            actions
                            suite
                            head=None
                            newest_judge=newest_judge.clone()
                        />
                    }
                })
                .collect_view()
        })
    };
    view! {
        <tbody class="bench-model">
            {head}
            {rest}
        </tbody>
    }
    .into_any()
}

/// A run's row in the code table and, opened, its settings and tasks below
/// it. `head` makes it a model's row: its name and badges.
#[component]
fn CodeCells(
    run: CodeBenchRun,
    tasks: Vec<CodeBenchTaskInfo>,
    actions: Actions,
    suite: CodeBenchSuite,
    head: Option<(AnyView, AnyView)>,
    newest_judge: Option<String>,
) -> impl IntoView {
    let details_open = RwSignal::new(false);
    let is_head = head.is_some();
    let (name, badges) = head.unwrap_or_else(|| {
        (
            view! { <span class="muted small">"Earlier run"</span> }.into_any(),
            ().into_any(),
        )
    });
    let delete =
        actions.delete_run_button(BenchmarkKind::from(suite), run.id, &run.model, &run.at_text);
    // Tests, quality, a column per task, time, output tokens and tok/s.
    let columns = tasks.len() + 5;
    let quality = run.quality();
    let quality_text = quality.map_or_else(|| "–".to_string(), |q| format!("{q:.1}"));
    let other_judge = quality.is_some()
        && (run.judge_mixed
            || run
                .judge_model
                .as_ref()
                .zip(newest_judge.as_ref())
                .is_some_and(|(judge, newest)| judge != newest));
    let figures = if run.state != CodeBenchState::Done {
        let error = run
            .error
            .clone()
            .unwrap_or_else(|| "the run did not finish".into());
        view! {
            <td colspan=columns.to_string() class="error small">
                {format!("No result: {error}")}
            </td>
        }
        .into_any()
    } else {
        let (passed, secs) = run_totals(&run);
        let total: u32 = run.tasks.iter().map(|t| t.total).sum();
        let output: u64 = run.tasks.iter().map(|t| t.output_tokens).sum();
        // The time the model spent, from each task's speed.
        let model_secs: f64 = run
            .tasks
            .iter()
            .filter_map(|t| Some(t.output_tokens as f64 / t.output_tps.filter(|v| *v > 0.0)?))
            .sum();
        let speed = if model_secs > 0.0 {
            tps((output as f64 / model_secs * 10.0).round() / 10.0)
        } else {
            "–".into()
        };
        let per_task = tasks
            .iter()
            .map(|info| {
                let cell = match run.tasks.iter().find(|t| t.name == info.name) {
                    None => view! { <span class="muted">"–"</span> }.into_any(),
                    Some(t) => {
                        let class = score_class(t);
                        let text = score_text(t);
                        view! {
                            <span class=class>
                                <span class="dot"></span>
                                {text}
                            </span>
                        }
                        .into_any()
                    }
                };
                view! { <td>{cell}</td> }
            })
            .collect_view();
        view! {
            <td>{format!("{passed}/{total}")}</td>
            <td class="quality-cell">
                {quality_text}
                {other_judge
                    .then(|| {
                        view! { <span class="muted small">"other judge, not comparable"</span> }
                    })}
            </td>
            {per_task}
            <td>{duration_text(secs)}</td>
            <td>{output.to_string()}</td>
            <td>{speed}</td>
        }
        .into_any()
    };
    let class = if is_head {
        "bench-head"
    } else {
        "bench-earlier"
    };
    let settings = run.settings.clone();
    let task_rows = run.tasks.clone();
    // The model, the figures, the date and the actions.
    let span = (columns + 3).to_string();
    // Type-erased like SpeedCells, which keeps rustc's query depth of
    // the release wasm build low (lib.rs).
    let row = view! {
        <tr class=class>
            <th scope="row">
                {name}
                <div class="bench-badges">{badges}</div>
                <button
                    type="button"
                    class="link small settings-toggle"
                    aria-expanded=move || details_open.get().to_string()
                    on:click=move |_| details_open.update(|o| *o = !*o)
                >
                    {move || if details_open.get() { "Hide details" } else { "Details" }}
                </button>
            </th>
            {figures}
            <td>{run.at_text.clone()}</td>
            <td>{delete}</td>
        </tr>
    }
    .into_any();
    let details = move || {
        details_open.get().then(|| {
            let tasks = task_rows
                .iter()
                .cloned()
                .map(|t| view! { <CodeBenchTaskRow task=t /> })
                .collect_view();
            view! {
                <tr class="bench-settings">
                    <td colspan=span.clone()>
                        <div class="bench-settings-text">
                            {run_settings_view(settings.clone())}
                            <ul class="list">{tasks}</ul>
                        </div>
                    </td>
                </tr>
            }
            .into_any()
        })
    };
    view! {
        {row}
        {details}
    }
    .into_any()
}

/// The badge text of a task: its score, or that it hit the time limit.
fn score_text(task: &CodeBenchTask) -> String {
    if task.timed_out {
        "Time limit".to_string()
    } else {
        format!("{}/{}", task.score(), task.total)
    }
}

/// The badge of a task: all of its tests count, some or none.
fn score_class(task: &CodeBenchTask) -> &'static str {
    if task.total > 0 && task.score() == task.total {
        "badge is-ok"
    } else if task.score() > 0 {
        "badge is-warn"
    } else {
        "badge is-bad"
    }
}

/// A task's size against its reference, as the card shows it ("1.8×
/// reference"); none while the reference has no counted line to compare with.
fn size_text(task: &CodeBenchTask) -> Option<String> {
    if task.reference_lines_changed == 0 {
        return None;
    }
    let ratio = task.lines_changed as f64 / task.reference_lines_changed as f64;
    Some(format!("{ratio:.1}× reference"))
}

#[component]
fn CodeBenchTaskRow(task: CodeBenchTask) -> impl IntoView {
    let tests = match (task.kind.as_str(), task.broken.len()) {
        ("repo", 0) => format!("{}/{} added tests pass", task.passed, task.total),
        ("repo", n) => format!(
            "{}/{} added tests pass, −{n} broken",
            task.passed, task.total
        ),
        ("new-repo", _) => format!("{}/{} hidden tests pass", task.passed, task.total),
        _ => format!("{}/{} tests", task.passed, task.total),
    };
    let mut figures = vec![tests];
    if let Some(secs) = task.total_secs {
        figures.push(duration_text(secs));
    }
    figures.push(format!("{} steps", task.steps));
    figures.push(format!(
        "{} in / {} out tokens",
        task.input_tokens, task.output_tokens
    ));
    if let Some(v) = task.output_tps {
        figures.push(tps(v));
    }
    // How large the change is against the reference solution.
    if let Some(size) = size_text(&task) {
        figures.push(size);
    }
    let class = score_class(&task);
    let badge = score_text(&task);
    let warnings = task.warnings_added.clone();
    let warnings_view = if warnings.is_empty() {
        view! { <p class="muted small">"No warnings added."</p> }.into_any()
    } else {
        view! {
            <p class="small strong">"Warnings added"</p>
            <pre class="lines">{warnings.join("\n")}</pre>
        }
        .into_any()
    };
    let files = task
        .files
        .iter()
        .map(|(path, text)| {
            view! {
                <p class="small strong">{path.clone()}</p>
                <pre class="lines">{text.clone()}</pre>
            }
        })
        .collect_view();
    let repo = task.kind == "repo";
    // A files or new-repo task's whole project is new, so its change is shown
    // against an empty folder.
    let diff = match task.diff.clone().filter(|d| !d.trim().is_empty()) {
        Some(diff) => {
            let heading = if repo {
                "Change against the checkout"
            } else {
                "Change against the empty folder"
            };
            view! {
                <p class="small strong">{heading}</p>
                <pre class="lines">{diff}</pre>
            }
            .into_any()
        }
        None if repo => view! { <p class="hint">"The agent changed nothing."</p> }.into_any(),
        None => ().into_any(),
    };
    // The reference the change is measured against, after the change itself.
    let reference = task
        .reference_diff
        .clone()
        .filter(|d| !d.trim().is_empty())
        .map(|reference| {
            view! {
                <p class="small strong">"Reference change"</p>
                <pre class="lines">{reference}</pre>
            }
        });
    // What the agent said last, e.g. why it stopped without a change.
    let last_message = task.last_message.clone().map(|text| {
        view! {
            <p class="small strong">"The agent's last message"</p>
            <pre class="lines">{text}</pre>
        }
    });
    let no_files = (task.files.is_empty() && !repo)
        .then(|| view! { <p class="hint">"The agent left no Python file."</p> });
    // Tests that passed before the change and fail after it.
    let broken = (!task.broken.is_empty()).then(|| {
        view! {
            <p class="error small">
                {match task.broken.len() {
                    1 => "Broken: 1 earlier test fails now".to_string(),
                    n => format!("Broken: {n} earlier tests fail now"),
                }}
            </p>
        }
    });
    let broken_list = (!task.broken.is_empty()).then(|| {
        view! {
            <p class="small strong">"Broken tests"</p>
            <pre class="lines">{task.broken.join("\n")}</pre>
        }
    });
    // The judge's grade, with one sentence per criterion; until the judge
    // runs, the line says why there is no score.
    let (quality_class, quality_text) = match (&task.quality, &task.quality_error) {
        (Some(q), _) => ("small strong", format!("Quality: {:.1}/10", q.score)),
        (None, Some(error)) => ("muted small", format!("Quality: –, {error}")),
        (None, None) => ("muted small", "Quality: –".to_string()),
    };
    let quality_section = match &task.quality {
        Some(q) => {
            let reasons = q
                .reasons
                .iter()
                .map(|r| {
                    view! {
                        <li>{format!("{} {}: {}", r.criterion, r.grade, r.reason)}</li>
                    }
                })
                .collect_view();
            let warnings = match q.warnings_added.len() {
                0 => "no warnings added".to_string(),
                1 => "1 warning added".to_string(),
                n => format!("{n} warnings added"),
            };
            let size = size_text(&task).unwrap_or_else(|| "no reference size".to_string());
            view! {
                <p class="small strong">"Quality"</p>
                <p class="small">{format!(
                    "Score {:.1}/10 · grade {:.1}/10 · {warnings} · {size}",
                    q.score,
                    q.grade,
                )}</p>
                <ul class="list">{reasons}</ul>
            }
            .into_any()
        }
        None => view! {
            <p class="small strong">"Quality"</p>
            <p class="muted small">"No judge graded this task."</p>
        }
        .into_any(),
    };
    view! {
        <li>
            <div class="grow">
                <p class="strong">{task.title.clone()}</p>
                <p class="muted small">{figures.join(" · ")}</p>
                {task.error.clone().map(|e| view! { <p class="error small">{e}</p> })}
                {broken}
                {warnings_view}
                <p class=quality_class>{quality_text}</p>
                <details class="advanced">
                    <summary>"Code and test output"</summary>
                    {last_message}
                    {files}
                    {no_files}
                    {diff}
                    {reference}
                    {broken_list}
                    {quality_section}
                    <p class="small strong">"Hidden tests"</p>
                    <pre class="lines">{task.test_output.clone()}</pre>
                </details>
            </div>
            <span class=class>
                <span class="dot"></span>
                {badge}
            </span>
        </li>
    }
}

/// How often the Strata page asks again while the update summary is written.
#[cfg(feature = "hydrate")]
const SUMMARY_POLL: std::time::Duration = std::time::Duration::from_secs(3);

/// What an update brings: the summary, then the commits it is based on.
#[component]
fn Changes(update: StrataUpdate, actions: Actions, blocked: Signal<bool>) -> impl IntoView {
    let (lines, note, by_strata, can_generate) = match update.summary {
        UpdateSummary::Written { lines, model } => {
            (lines, format!("Summary by Strata ({model})"), true, false)
        }
        UpdateSummary::Writing { fallback } => (
            fallback,
            "Strata is writing a summary…".to_string(),
            false,
            false,
        ),
        UpdateSummary::Unavailable { fallback, reason } => (
            fallback,
            format!(
                "Summary not available: {}",
                reason.as_deref().unwrap_or("Strata isn't ready")
            ),
            false,
            true,
        ),
    };
    let generate = can_generate.then(|| {
        let summarize = actions.summarize;
        let why_not = update.blocked.clone();
        let refused = why_not.is_some();
        let hint = (update.wakes_pc && !refused)
            .then(|| view! { <span class="muted small">"Wakes the PC"</span> });
        view! {
            <div class="actions">
                <button
                    type="button"
                    class="secondary"
                    disabled=move || refused || blocked.get() || summarize.pending().get()
                    on:click=move |_| {
                        summarize.dispatch(GenerateUpdateSummary {});
                    }
                >
                    "Generate summary now"
                </button>
                {hint}
            </div>
            {why_not.map(|w| view! { <p class="muted small">{w}</p> })}
        }
    });
    let count = update.commits.len() as u64 + update.left_out;
    let more = (update.left_out > 0).then(|| format!("and {} more", update.left_out));
    view! {
        <div class="update-changes">
            {if by_strata {
                view! {
                    <ul class="update-summary">
                        {lines.into_iter().map(|l| view! { <li>{l}</li> }).collect_view()}
                    </ul>
                }
                    .into_any()
            } else {
                lines.into_iter().map(|l| view! { <p>{l}</p> }).collect_view().into_any()
            }}
            <p class="muted small">{note}</p>
            {generate}
            {(!update.commits.is_empty())
                .then(|| {
                    view! {
                        <details class="update-commits">
                            <summary>
                                {format!("Show {count} change{}", if count == 1 { "" } else { "s" })}
                            </summary>
                            <ul>
                                {update
                                    .commits
                                    .into_iter()
                                    .map(|c| {
                                        let short = match c.url {
                                            Some(url) => {
                                                view! {
                                                    <a href=url target="_blank" rel="noopener noreferrer">
                                                        <code>{c.short}</code>
                                                    </a>
                                                }
                                                    .into_any()
                                            }
                                            None => view! { <code>{c.short}</code> }.into_any(),
                                        };
                                        view! {
                                            <li>
                                                {short}
                                                " "
                                                <span>{c.subject}</span>
                                                " "
                                                <span class="muted small">{c.date_text}</span>
                                            </li>
                                        }
                                    })
                                    .collect_view()}
                            </ul>
                            {more.map(|m| view! { <p class="muted small">{m}</p> })}
                        </details>
                    }
                })}
            {update
                .compare_url
                .map(|url| {
                    view! {
                        <p class="small">
                            <a href=url target="_blank" rel="noopener noreferrer">
                                "Compare on GitHub"
                            </a>
                        </p>
                    }
                })}
        </div>
    }
}

/// About how long one benchmark takes, as the PC service says.
const BENCH_MINUTES: usize = 10;

/// The speed benchmark as a table: each model's latest result, its earlier
/// runs under it, and the buttons that run one or compare them all.
#[component]
fn Benchmarks(
    info: StrataInfo,
    history: Vec<SpeedModelRuns>,
    actions: Actions,
    blocked: Signal<bool>,
) -> impl IntoView {
    let confirm = expect_context::<Confirm>();
    let active = info.models.iter().find(|m| m.active).map(|m| m.id.clone());
    // On the Strata Terminal, results from the old folder's BENCH.bat
    // measured differently: they are marked and never the fastest.
    let terminal = info.install == Some(StrataInstall::Terminal);
    let comparable =
        move |run: &SpeedRun| !terminal || run.record.tool == Some(BenchTool::StrataBench);
    let marked = move |run: &SpeedRun| run.record.decode_tps.is_some() && !comparable(run);
    let decode = |m: &SpeedModelRuns| latest_speed(m).and_then(|r| r.record.decode_tps);
    let mut models = history;
    models.sort_by(|a, b| {
        decode(b)
            .unwrap_or(-1.0)
            .total_cmp(&decode(a).unwrap_or(-1.0))
            .then_with(|| a.model.cmp(&b.model))
    });
    let older = models.iter().flat_map(|m| &m.runs).any(marked);
    let fastest = models
        .iter()
        .filter(|m| m.installed)
        .find(|m| latest_speed(m).is_some_and(|r| comparable(r) && r.record.decode_tps.is_some()))
        .map(|m| m.model.clone());
    let table = if models.is_empty() {
        view! { <p>"No benchmark has run yet."</p> }.into_any()
    } else {
        let rows = models
            .into_iter()
            .map(|m| {
                let is_active = active.as_deref() == Some(m.model.as_str());
                let is_fastest = fastest.as_deref() == Some(m.model.as_str());
                view! { <SpeedModel runs=m is_active is_fastest terminal actions blocked /> }
            })
            .collect_view();
        view! {
            <div class="table-scroll bench-table">
                <table>
                    <thead>
                        <tr>
                            <th scope="col">"Model"</th>
                            <th scope="col">"Decode"</th>
                            <th scope="col">"Prompt"</th>
                            <th scope="col">"Context"</th>
                            <th scope="col">"Speed projection"</th>
                            <th scope="col">"Strata version"</th>
                            <th scope="col">"Date"</th>
                            <th scope="col"><span class="visually-hidden">"Actions"</span></th>
                        </tr>
                    </thead>
                    {rows}
                </table>
            </div>
        }
        .into_any()
    };
    let runs = info.models.len();
    let compare = move |_| {
        let question = Question {
            title: "Compare all models?".into(),
            text: format!(
                "{runs} runs, about {} minutes. Strata switches between the models, and requests wait meanwhile. The active model comes back at the end.",
                runs * BENCH_MINUTES
            ),
            confirm: "Compare models",
            danger: false,
        };
        confirm.ask(question, move || actions.job(StrataJobKind::CompareModels));
    };
    view! {
        <section class="card">
            <h2>"Benchmark"</h2>
            {table}
            {older
                .then(|| {
                    view! {
                        <p class="muted small">
                            "Results marked BENCH.bat came from the old Strata folder. Strata's standard benchmark measures differently, so they are not comparable; run the benchmark again."
                        </p>
                    }
                })}
            <p class="muted small">
                "Run benchmark measures the active model. Requests wait while it runs. Click a model for its earlier runs."
            </p>
            {actions.delete_error(BenchmarkKind::Speed)}
            <div class="actions">
                <button
                    type="button"
                    class="secondary"
                    disabled=move || blocked.get()
                    on:click=move |_| actions.job(StrataJobKind::Benchmark)
                >
                    "Run benchmark"
                </button>
                <button
                    type="button"
                    class="secondary"
                    disabled=move || blocked.get() || runs < 2
                    on:click=compare
                >
                    "Compare models"
                </button>
            </div>
        </section>
    }
}

/// The run a model's row shows: its latest successful one.
fn latest_speed(model: &SpeedModelRuns) -> Option<&SpeedRun> {
    model.runs.iter().find(|r| !r.failed)
}

/// `38.5` → `38.5 tok/s`.
fn tps(v: f64) -> String {
    format!("{v} tok/s")
}

/// A model in the speed table: its row with the latest result, and its
/// other runs once opened.
#[component]
fn SpeedModel(
    runs: SpeedModelRuns,
    is_active: bool,
    is_fastest: bool,
    /// On the Strata Terminal: BENCH.bat results are marked.
    terminal: bool,
    actions: Actions,
    blocked: Signal<bool>,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let shown = latest_speed(&runs).cloned();
    // A model whose runs all failed shows the newest failure.
    let head_run = shown.clone().or_else(|| runs.runs.first().cloned());
    let others: Vec<SpeedRun> = runs
        .runs
        .iter()
        .filter(|r| head_run.as_ref().is_none_or(|h| h.id != r.id))
        .cloned()
        .collect();
    // The newest run failed after the result the row shows.
    let failed_since = shown.is_some() && runs.runs.first().is_some_and(|r| r.failed);
    let can_open = !others.is_empty();
    let can_activate = !is_active && shown.is_some() && runs.installed;
    let id = runs.model.clone();
    let name = if can_open {
        let model = runs.model.clone();
        view! {
            <button
                type="button"
                class="link"
                aria-expanded=move || open.get().to_string()
                on:click=move |_| open.update(|o| *o = !*o)
            >
                {move || if open.get() { "▾ " } else { "▸ " }}
                {model.clone()}
            </button>
        }
        .into_any()
    } else {
        view! { <span class="strong">{runs.model.clone()}</span> }.into_any()
    };
    let delete_all = (!runs.installed)
        .then(|| actions.delete_model_button(BenchmarkKind::Speed, &runs.model, runs.runs.len()));
    let badges = view! {
        {is_fastest
            .then(|| {
                view! {
                    <span class="badge is-ok">
                        <span class="dot"></span>
                        "Fastest"
                    </span>
                }
            })}
        {is_active
            .then(|| {
                view! {
                    <span class="badge is-idle">
                        <span class="dot"></span>
                        "Active"
                    </span>
                }
            })}
        {(!runs.installed).then(|| view! { <span class="muted small">"Not installed"</span> })}
        {failed_since.then(|| view! { <span class="error small">"Last run failed"</span> })}
        {delete_all}
    };
    let activate = can_activate.then(|| {
        view! {
            <button
                type="button"
                class="secondary"
                disabled=move || blocked.get()
                on:click=move |_| actions.model_job(StrataJobKind::Activate, id.clone())
            >
                "Make active"
            </button>
        }
    });
    let head = head_run.map(|run| {
        view! { <SpeedCells run terminal actions head=Some((name, badges.into_any(), activate.into_any())) /> }
    });
    let rest = move || {
        open.get().then(|| {
            others
                .iter()
                .cloned()
                .map(|run| view! { <SpeedCells run terminal actions head=None /> })
                .collect_view()
        })
    };
    view! {
        <tbody class="bench-model">
            {head}
            {rest}
        </tbody>
    }
    .into_any()
}

/// A run's row in the speed table and, opened, its settings below it.
/// `head` makes it a model's row: its name, badges and actions.
#[component]
fn SpeedCells(
    run: SpeedRun,
    terminal: bool,
    actions: Actions,
    head: Option<(AnyView, AnyView, AnyView)>,
) -> impl IntoView {
    let delete = actions.delete_run_button(
        BenchmarkKind::Speed,
        run.id,
        &run.record.model,
        &run.at_text,
    );
    let settings_open = RwSignal::new(false);
    let is_head = head.is_some();
    let (name, badges, model_actions) = match head {
        Some((name, badges, model_actions)) => (name, badges, model_actions),
        None => (
            view! { <span class="muted small">"Earlier run"</span> }.into_any(),
            ().into_any(),
            ().into_any(),
        ),
    };
    let r = &run.record;
    let older = terminal && r.decode_tps.is_some() && r.tool != Some(BenchTool::StrataBench);
    let figures = if run.failed {
        let error = r.error.clone().unwrap_or_else(|| "no reason given".into());
        view! {
            <td colspan="5" class="error small">{format!("No result: {error}")}</td>
        }
        .into_any()
    } else {
        let decode = match r.decode_tps {
            Some(v) => tps(v),
            None => r.result.clone(),
        };
        view! {
            <td>{decode}</td>
            <td>{r.prompt_tps.map_or("–".to_string(), tps)}</td>
            <td>{r.context.map_or("–".to_string(), |c| format!("{}K", c / 1024))}</td>
            <td>
                {match r.speed_projection {
                    Some(true) => "on",
                    Some(false) => "off",
                    None => "–",
                }}
            </td>
            <td>{r.version.clone().unwrap_or_else(|| "–".into())}</td>
        }
        .into_any()
    };
    let settings = run.settings.clone();
    let class = if is_head {
        "bench-head"
    } else {
        "bench-earlier"
    };
    view! {
        <tr class=class>
            <th scope="row">
                {name}
                <div class="bench-badges">
                    {badges}
                    {older
                        .then(|| {
                            view! { <span class="muted small">"BENCH.bat, not comparable"</span> }
                        })}
                </div>
                <button
                    type="button"
                    class="link small settings-toggle"
                    aria-expanded=move || settings_open.get().to_string()
                    on:click=move |_| settings_open.update(|o| *o = !*o)
                >
                    {move || if settings_open.get() { "Hide settings" } else { "Settings" }}
                </button>
            </th>
            {figures}
            <td>{run.at_text.clone()}</td>
            <td>
                <div class="bench-actions">{model_actions} {delete}</div>
            </td>
        </tr>
        {move || {
            settings_open
                .get()
                .then(|| {
                    view! {
                        <tr class="bench-settings">
                            <td colspan="8">
                                <div class="bench-settings-text">
                                    {run_settings_view(settings.clone())}
                                </div>
                            </td>
                        </tr>
                    }
                })
        }}
    }
    .into_any()
}

/// What a run ran with, or that it is not known.
fn run_settings_view(settings: Option<RunSettings>) -> impl IntoView {
    let Some(s) = settings else {
        return view! { <p class="muted small">"Settings not recorded."</p> }.into_any();
    };
    let mut with = Vec::new();
    with.push(match s.context {
        Some(c) => format!("{}K context", c / 1024),
        None => "context not known".into(),
    });
    match s.speed_projection {
        Some(true) => with.push("speed projection on".into()),
        Some(false) => with.push("speed projection off".into()),
        None => {}
    }
    if let Some(v) = &s.strata_version {
        with.push(format!("Strata {v}"));
    }
    let preset = match &s.preset {
        Some(p) if p.settings.is_empty() => format!("Preset: {}", p.name),
        Some(p) => format!("Preset: {} ({})", p.name, p.settings.join(", ")),
        None => "Preset: none".into(),
    };
    let env = match &s.env {
        Some(env) if env.is_empty() => "Engine environment: none".to_string(),
        Some(env) => format!(
            "Engine environment: {}",
            env.iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" ")
        ),
        None => "Engine environment: not known".into(),
    };
    let options = match &s.engine_options {
        Some(o) if o.is_empty() => "Engine options: none".to_string(),
        Some(o) => format!("Engine options: {}", o.join(" ")),
        None => "Engine options: not known".into(),
    };
    view! {
        <div class="run-settings small">
            <p>{with.join(" · ")}</p>
            <p>{preset}</p>
            <p>{env}</p>
            <p>{options}</p>
            {s.sampling.as_ref().map(sampling_lines)}
        </div>
    }
    .into_any()
}

/// The switch for relay mode: Strata listens on the PC only, and the PC
/// service passes the proxy's requests on to it.
#[component]
fn Relay(view: RelayView, action: ServerAction<SetRelay>) -> impl IntoView {
    let RelayView {
        on,
        switching,
        blocked,
    } = view;
    let locked = blocked.is_some() || switching;
    let state = if switching {
        "Switching: Strata runs with the new mode from its next start, once it has finished its requests."
    } else if on {
        "On: Strata listens on the PC only, and the PC service passes the proxy's requests on to it."
    } else {
        "Off: the proxy reaches Strata directly over the network."
    };
    view! {
        <section class="card" aria-label="Relay mode">
            <h2>"Relay mode"</h2>
            <div>
                <input
                    id="relay-mode"
                    type="checkbox"
                    prop:checked=on
                    disabled=move || locked || action.pending().get()
                    on:change=move |ev| {
                        action.dispatch(SetRelay { on: event_target_checked(&ev) });
                    }
                />
                <label for="relay-mode" class="inline">
                    " Relay through the PC service"
                </label>
            </div>
            <p class="muted" role="status">{state}</p>
            {blocked.map(|why| view! { <p class="hint">{why}</p> })}
            <p class="hint">
                "In relay mode other devices on the network no longer reach Strata. A switch restarts Strata once it is idle."
            </p>
            {action_error(action.value())}
        </section>
    }
}

/// The cleanup choices of saved conversations, in hours, with their words.
const CLEANUP_CHOICES: [(u32, &str); 5] = [
    (0, "Never"),
    (6, "6 hours"),
    (24, "24 hours"),
    (72, "3 days"),
    (168, "7 days"),
];

/// *Keep conversations across restarts*: the switch, the cleanup choice,
/// the disk the saved conversations take and the models that keep none.
#[component]
fn SavedConversations(
    cache: ConversationCache,
    /// The installed models, by id.
    installed: Vec<String>,
    /// A model is active: a switch restarts Strata once it is idle.
    active: bool,
    action: ServerAction<SetConversationCache>,
    blocked: Signal<bool>,
) -> impl IntoView {
    let ConversationCache {
        keep,
        delete_after_hours,
        bytes,
        models,
    } = cache;
    let missing: Vec<String> = installed
        .into_iter()
        .filter(|id| !models.contains(id))
        .collect();
    let send = move |keep: bool, hours: u32| {
        action.dispatch(SetConversationCache {
            keep,
            delete_after_hours: hours,
        });
    };
    // The switch asked for while a model is active: the section asks first,
    // since Strata restarts.
    let asking = RwSignal::new(None::<bool>);
    let switch = move |ev: leptos::ev::Event| {
        let on = event_target_checked(&ev);
        // The switch shows what the PC service reports: it moves once the
        // job has kept the new value.
        #[cfg(feature = "hydrate")]
        event_target::<web_sys::HtmlInputElement>(&ev).set_checked(!on);
        if active {
            asking.set(Some(on));
        } else {
            send(on, delete_after_hours);
        }
    };
    let question = move || {
        asking.get().map(|on| {
            let text = if on {
                "Strata restarts once it is idle, and keeps its conversations from then on."
            } else {
                "Strata restarts once it is idle, and the saved conversations are deleted."
            };
            view! {
                <div role="group" aria-label="Confirm the switch">
                    <p class="warning">{text}</p>
                    <div class="actions">
                        <button
                            type="button"
                            class=if on { "" } else { "danger" }
                            on:click=move |_| {
                                asking.set(None);
                                send(on, delete_after_hours);
                            }
                        >
                            {if on { "Keep conversations" } else { "Stop keeping" }}
                        </button>
                        <button type="button" class="secondary" on:click=move |_| asking.set(None)>
                            "Cancel"
                        </button>
                    </div>
                </div>
            }
        })
    };
    let choose = move |ev: leptos::ev::Event| {
        if let Ok(hours) = event_target_value(&ev).parse::<u32>() {
            send(true, hours);
        }
    };
    let details = keep.then(|| {
        let options = CLEANUP_CHOICES
            .iter()
            .map(|&(hours, words)| {
                view! {
                    <option value=hours.to_string() selected=hours == delete_after_hours>
                        {words}
                    </option>
                }
            })
            .collect_view();
        let missing = (!missing.is_empty()).then(|| {
            view! { <p class="hint">{format!("Not for: {}", missing.join(", "))}</p> }
        });
        view! {
            <div class="field">
                <label for="conversation-cleanup">"Delete conversations not used for"</label>
                <select
                    id="conversation-cleanup"
                    disabled=move || blocked.get() || action.pending().get()
                    on:change=choose
                >
                    {options}
                </select>
            </div>
            <p class="muted" role="status">{format!("Saved conversations: {}", bytes_gb(bytes))}</p>
            {missing}
        }
    });
    view! {
        <section class="card" aria-label="Saved conversations">
            <h2>"Saved conversations"</h2>
            <div>
                <input
                    id="keep-conversations"
                    type="checkbox"
                    prop:checked=keep
                    disabled=move || blocked.get() || action.pending().get()
                    on:change=switch
                />
                <label for="keep-conversations" class="inline">
                    " Keep conversations across restarts"
                </label>
            </div>
            {question}
            {details}
            <p class="hint">
                "Strata keeps the conversations of the model that runs: starting another model deletes the saved conversations of the others."
            </p>
            {action_error(action.value())}
        </section>
    }
}

#[component]
fn StrataKey(unreported: bool) -> impl IntoView {
    view! {
        <section class="card">
            <h2>"Strata key"</h2>
            <p class="muted">
                "Only the proxy and Strata know it. The PC service makes a new one at every start of Strata, and the proxy takes it over by itself. Clients use their own API keys under Access."
            </p>
            {unreported.then(|| view! { <p class="warning" role="status">{TOO_OLD_FOR_KEY}</p> })}
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sized_task(lines_changed: u64, reference_lines_changed: u64) -> CodeBenchTask {
        serde_json::from_value(serde_json::json!({
            "name": "roman",
            "title": "Roman numerals",
            "state": "done",
            "lines_changed": lines_changed,
            "reference_lines_changed": reference_lines_changed,
        }))
        .unwrap()
    }

    #[test]
    fn a_reference_with_no_counted_line_shows_no_size() {
        assert_eq!(size_text(&sized_task(3, 0)), None);
    }

    #[test]
    fn the_size_is_rounded_to_one_decimal() {
        assert_eq!(
            size_text(&sized_task(3, 2)).as_deref(),
            Some("1.5× reference")
        );
    }

    #[test]
    fn running_time_counts_minutes_then_hours() {
        assert_eq!(running_text(59), "0m");
        assert_eq!(running_text(12 * 60 + 30), "12m");
        assert_eq!(running_text(65 * 60), "1h 05m");
    }

    #[test]
    fn engine_options_go_one_per_line_with_odd_values_quoted() {
        let args: Vec<String> = [
            "--threads",
            "8",
            "--x",
            "a b",
            "",
            "say \"hi\"",
            "--no-mmap",
        ]
        .map(Into::into)
        .into();
        assert_eq!(
            option_lines(&args, '\n'),
            "--threads 8\n--x \"a b\" \"\" \"say \\\"hi\\\"\"\n--no-mmap"
        );
        assert_eq!(option_lines(&[], '\n'), "");
        let path: Vec<String> = ["--x", "C:\\My Models\\"].map(Into::into).into();
        assert_eq!(option_lines(&path, '\n'), "--x \"C:\\\\My Models\\\\\"");
    }

    #[test]
    fn a_pasted_json_list_becomes_lines() {
        assert_eq!(
            as_lines(r#" ["--threads", "8", "--x", "a b"]"#.into()),
            "--threads 8\n--x \"a b\""
        );
        assert_eq!(as_lines("[\"--threads\", ".into()), "[\"--threads\", ");
        assert_eq!(as_lines("--threads 8".into()), "--threads 8");
    }

    #[test]
    fn a_pasted_json_object_becomes_environment_lines() {
        assert_eq!(
            env_as_lines(r#" {"STRATA_X": "1", "A": "b c=d"}"#.into()),
            "A=b c=d\nSTRATA_X=1"
        );
        assert_eq!(env_as_lines("{\"X\": 1}".into()), "{\"X\": 1}");
        assert_eq!(env_as_lines("X=1".into()), "X=1");
    }

    fn speed(label: &str, tok_s: f64) -> TuneSpeed {
        TuneSpeed {
            label: label.into(),
            tok_s,
        }
    }

    #[test]
    fn a_tunes_speeds_name_the_current_settings_and_mark_the_fastest() {
        let rows = speed_rows(&[
            speed("base", 171.4),
            speed("Keep more of the conversation in graphics memory", 172.2),
            speed("Run the control thread on the last CPU core", 168.0),
        ]);
        assert_eq!(
            rows,
            [
                "Your current settings: 171.4 tok/s",
                "Keep more of the conversation in graphics memory: 172.2 tok/s (+0.5 %) · fastest so far",
                "Run the control thread on the last CPU core: 168.0 tok/s (-2.0 %)",
            ]
        );
        // The current settings alone are no leader yet.
        assert_eq!(
            speed_rows(&[speed("base", 171.4)]),
            ["Your current settings: 171.4 tok/s"]
        );
        // Without them, nothing to compare with.
        assert_eq!(
            speed_rows(&[
                speed("Shorter speculative window", 30.0),
                speed("Longer", 29.0)
            ]),
            [
                "Shorter speculative window: 30.0 tok/s · fastest so far",
                "Longer: 29.0 tok/s"
            ]
        );
        // Of equally fast ones, the first leads.
        assert_eq!(
            speed_rows(&[speed("base", 171.4), speed("Longer", 171.4)]),
            [
                "Your current settings: 171.4 tok/s · fastest so far",
                "Longer: 171.4 tok/s (+0.0 %)"
            ]
        );
        assert!(speed_rows(&[]).is_empty());
    }

    fn presets(active: bool, state: Option<PresetState>, reasons: &[&str]) -> StrataPresets {
        StrataPresets {
            latest: Some(StrataPreset {
                id: "3f2a9c0e5b7d41c8a6e2f1b0d9c8e7a6".into(),
                name: "IQ3_XXS 64K – Full speed".into(),
                active,
                state,
                reasons: reasons.iter().map(|r| r.to_string()).collect(),
                gain_pct: Some(12.4),
                settings: vec!["--kv-resident 65536".into()],
                decode_tps: Some(35.1),
                base_tps: Some(31.2),
            }),
            other_context: false,
        }
    }

    #[test]
    fn the_preset_line_says_each_state() {
        let line = |p: &StrataPresets| preset_text(p).unwrap();
        assert_eq!(
            line(&presets(true, Some(PresetState::Fresh), &[])),
            "Preset IQ3_XXS 64K – Full speed (+12%): active"
        );
        assert_eq!(
            line(&presets(
                true,
                Some(PresetState::Soft),
                &["the graphics driver changed"]
            )),
            "Preset IQ3_XXS 64K – Full speed (+12%): active; re-check offered, because the graphics driver changed"
        );
        assert_eq!(
            line(&presets(
                true,
                Some(PresetState::Hard),
                &["the graphics card changed", "the model file changed"]
            )),
            "Preset IQ3_XXS 64K – Full speed (+12%): not applied, because the graphics card changed, the model file changed; tune again"
        );
        assert_eq!(
            line(&presets(false, None, &[])),
            "Preset IQ3_XXS 64K – Full speed (+12%): not applied"
        );
    }

    #[test]
    fn after_a_context_switch_nothing_is_tuned_for_it() {
        let other = StrataPresets {
            latest: None,
            other_context: true,
        };
        assert_eq!(preset_text(&other).unwrap(), "No tuning for this context");
        let never = StrataPresets {
            latest: None,
            other_context: false,
        };
        assert_eq!(preset_text(&never), None);
    }
}
