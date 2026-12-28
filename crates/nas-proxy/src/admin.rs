//! The proxy's side of the web UI: what its server functions call.

use std::{
    net::IpAddr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures_util::{FutureExt, future::BoxFuture, stream::BoxStream};
use strata_admin_ui::{
    api::{self as ui, ForcedRestart},
    api::{
        ApiKeyInfo, ApiKeysView, BenchmarkKind, CodeBenchPage, CodeBenchSuite, CreatedKey,
        HistoryView, KeepAwakeChoice, KeyModelName, OutputMessage, Overview, PcSetupCommand,
        RequestLogMessage, Session, SettingEntry, SettingSuggestion, SettingValue, SettingsView,
        Setup, Source, StrataJobForm, StrataPage, TransportCheckView,
    },
    labels::{NO_AGENT, NO_ANSWER, NO_MAC, NOT_CONFIGURED},
    server::{Backend, SharedBackend},
};

use crate::{
    agent::SleepAnswer,
    api_keys::{KeyInfo, ModelName},
    auth::{AuthError, SessionState},
    clock, code_bench,
    events::EventKind,
    overview, settings,
    state::AppState,
    timeouts,
};

/// Detail of events caused by a button on the overview.
const BY_UI: &str = "from the web UI";

/// A delete of a run the proxy does not keep, e.g. deleted in another tab.
const NO_RUN: &str = "This run is gone already. Reload the page.";
const NO_RUNS: &str = "These runs are gone already. Reload the page.";

struct UiBackend(Arc<AppState>);

/// Runs `work` on the blocking pool.
async fn blocking(
    work: impl FnOnce() -> Result<String, String> + Send + 'static,
) -> Result<String, String> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|e| Err(format!("Internal error: {e}")))
}

pub fn backend(state: &Arc<AppState>) -> SharedBackend {
    Arc::new(UiBackend(Arc::clone(state)))
}

impl Backend for UiBackend {
    fn session(&self, token: Option<&str>) -> Session {
        match self.0.auth.session_state(token) {
            SessionState::Anonymous => Session::Anonymous,
            SessionState::MustChange => Session::MustChange,
            SessionState::Ready => Session::Ready,
        }
    }

    // Hashing a password takes the CPU for a while: off the async workers,
    // so the proxy answers and checks on the PC meanwhile.
    fn login(
        &self,
        password: String,
        client: IpAddr,
    ) -> BoxFuture<'static, Result<String, String>> {
        let state = Arc::clone(&self.0);
        blocking(move || {
            state
                .auth
                .login(&password, client)
                .map_err(|e| e.to_string())
        })
        .boxed()
    }

    fn change_password(
        &self,
        token: String,
        current: String,
        new: String,
        client: IpAddr,
    ) -> BoxFuture<'static, Result<String, String>> {
        let state = Arc::clone(&self.0);
        blocking(move || {
            let result = state.auth.change_password(&token, &current, &new, client);
            if result.is_ok() {
                state.events.record(EventKind::PasswordChanged, None);
            }
            result.map_err(|e: AuthError| e.to_string())
        })
        .boxed()
    }

    fn logout(&self, token: &str) {
        self.0.auth.logout(token);
    }

    fn settings(&self) -> SettingsView {
        let entries = self
            .0
            .settings
            .entries()
            .into_iter()
            .map(|e| SettingEntry {
                key: e.field.key.to_string(),
                value: e.value,
                source: match e.source {
                    settings::Source::Reported => Source::Reported,
                    settings::Source::Saved => Source::Saved,
                    settings::Source::Env => Source::Env,
                    settings::Source::Default => Source::Default,
                },
                saved: e.saved,
                restart: e.field.restart,
                secret: e.field.secret,
                optional: e.field.optional,
                switch: e.field.switch,
                suggestion: timeouts::suggestion(&self.0, e.field.key).map(|s| SettingSuggestion {
                    secs: s.secs,
                    from: s.from,
                }),
            })
            .collect();
        SettingsView {
            persistent: self.0.settings.persistent(),
            configured: self.0.cfg().strata_url.is_some(),
            entries,
            version: env!("CARGO_PKG_VERSION").to_string(),
            data_dir: self
                .0
                .cfg()
                .data_dir
                .as_ref()
                .map(|d| d.display().to_string()),
        }
    }

    fn save_settings(&self, values: &[SettingValue]) -> Result<(), (Option<String>, String)> {
        let secret = |key: &str| crate::config::find_field(key).is_some_and(|f| f.secret);
        let values: Vec<(&str, &str)> = values
            .iter()
            .filter(|v| !(secret(&v.key) && v.value.trim().is_empty()))
            .map(|v| (v.key.as_str(), v.value.as_str()))
            .collect();
        self.0
            .settings
            .set_many(&values)
            .map_err(|(key, e)| (key, e.to_string()))?;
        for (key, _) in values {
            self.0
                .events
                .record(EventKind::SettingSaved, Some(key.to_string()));
        }
        self.settle_broken_bodies();
        Ok(())
    }

    fn reset_setting(&self, key: &str) -> Result<(), String> {
        self.0.settings.reset(key).map_err(|e| e.to_string())?;
        self.0
            .events
            .record(EventKind::SettingReset, Some(key.to_string()));
        self.settle_broken_bodies();
        Ok(())
    }

    fn setup(&self) -> Setup {
        overview::setup(&self.0)
    }

    fn overview(&self) -> BoxStream<'static, Overview> {
        overview::watch(&self.0)
    }

    fn strata_output(&self) -> BoxStream<'static, OutputMessage> {
        crate::strata_output::watch(&self.0)
    }

    fn requests(&self) -> BoxStream<'static, RequestLogMessage> {
        crate::request_log::watch(&self.0)
    }

    fn wake(&self) -> Result<(), String> {
        let cfg = self.0.cfg();
        if cfg.strata_url.is_none() {
            return Err(NOT_CONFIGURED.into());
        }
        if cfg.pc_mac.is_none() {
            return Err(NO_MAC.into());
        }
        self.0
            .events
            .record(EventKind::WakeRequested, Some(BY_UI.into()));
        let state = Arc::clone(&self.0);
        tokio::spawn(async move {
            state.overview.refresh_now();
            if state.ensure_awake().await.is_ok() {
                // Woken on purpose: count the idle time from now.
                state.touch();
            }
            state.overview.refresh_now();
        });
        Ok(())
    }

    fn sleep_now(&self) -> BoxFuture<'static, Result<ui::SleepAnswer, String>> {
        let state = Arc::clone(&self.0);
        async move {
            let agent = state.agent();
            if !agent.configured() {
                return Err(NO_AGENT.to_string());
            }
            state
                .events
                .record(EventKind::SleepRequested, Some(BY_UI.into()));
            let answer = state.request_sleep(&agent).await;
            state.overview.refresh_now();
            match answer {
                Ok(SleepAnswer::Accepted) => Ok(ui::SleepAnswer::Accepted),
                Ok(SleepAnswer::Refused(reason)) => Ok(ui::SleepAnswer::Refused { reason }),
                Err(_) => Err(NO_ANSWER.to_string()),
            }
        }
        .boxed()
    }

    fn force_sleep(&self) -> BoxFuture<'static, Result<(), String>> {
        let state = Arc::clone(&self.0);
        async move { crate::forced::sleep(&state, BY_UI).await }.boxed()
    }

    fn plan_restart(&self) -> Result<(), String> {
        let planned = self.0.plan_restart(BY_UI);
        self.0.overview.refresh_now();
        planned
    }

    fn cancel_restart(&self) {
        self.0.cancel_restart(BY_UI);
        self.0.overview.refresh_now();
    }

    fn plan_pc_service_update(&self) -> Result<(), String> {
        let planned = crate::pc_setup::plan(&self.0, BY_UI);
        self.0.overview.refresh_now();
        planned
    }

    fn cancel_pc_service_update(&self) {
        crate::pc_setup::cancel_plan(&self.0, BY_UI);
        self.0.overview.refresh_now();
    }

    fn force_restart_strata(&self) -> BoxFuture<'static, Result<ForcedRestart, String>> {
        let state = Arc::clone(&self.0);
        async move { crate::forced::restart_strata(&state, BY_UI).await }.boxed()
    }

    fn set_gaming(&self, enabled: bool) -> BoxFuture<'static, Result<(), String>> {
        let state = Arc::clone(&self.0);
        async move {
            state.overview.refresh_now();
            let result = state
                .set_gaming(enabled, BY_UI)
                .await
                .map_err(|e| e.to_string());
            state.overview.refresh_now();
            result
        }
        .boxed()
    }

    fn keep_awake(&self, choice: KeepAwakeChoice) -> Result<(), String> {
        let now = SystemTime::now();
        let until = match choice {
            KeepAwakeChoice::OneHour => now + Duration::from_secs(3600),
            KeepAwakeChoice::FourHours => now + Duration::from_secs(4 * 3600),
            KeepAwakeChoice::EightHours => now + Duration::from_secs(8 * 3600),
            KeepAwakeChoice::Morning => {
                UNIX_EPOCH + Duration::from_secs(clock::next_morning_unix())
            }
            KeepAwakeChoice::Off => {
                if self.0.snapshot().keep_awake_until.is_some() {
                    self.0
                        .events
                        .record(EventKind::KeepAwakeEnded, Some(BY_UI.into()));
                }
                self.0.set_keep_awake(None);
                return Ok(());
            }
        };
        self.0.set_keep_awake(Some(until));
        let text = clock::local_text(clock::unix(until));
        self.0.events.record(
            EventKind::KeepAwakeSet,
            Some(format!("until {text}, {BY_UI}")),
        );
        Ok(())
    }

    fn api_keys(&self) -> ApiKeysView {
        ApiKeysView {
            persistent: self.0.api_keys.persistent(),
            keys: self.0.api_keys.list().into_iter().map(key_info).collect(),
        }
    }

    fn create_api_key(&self, name: &str, model_name: KeyModelName) -> Result<CreatedKey, String> {
        let (key, info) = self
            .0
            .api_keys
            .create(name, model_name_from_ui(model_name))
            .map_err(|e| e.to_string())?;
        self.0
            .events
            .record(EventKind::ApiKeyCreated, Some(info.name.clone()));
        self.0.overview.refresh_now();
        Ok(CreatedKey {
            key,
            info: key_info(info),
        })
    }

    fn set_api_key_model_name(
        &self,
        name: &str,
        prefix: &str,
        model_name: KeyModelName,
    ) -> Result<(), String> {
        self.0
            .api_keys
            .set_model_name(name, prefix, model_name_from_ui(model_name))
            .map_err(|e| e.to_string())
    }

    fn revoke_api_key(&self, name: &str, prefix: &str) -> Result<(), String> {
        self.0
            .api_keys
            .revoke(name, prefix)
            .map_err(|e| e.to_string())?;
        self.0
            .events
            .record(EventKind::ApiKeyRevoked, Some(name.to_string()));
        self.0.overview.refresh_now();
        Ok(())
    }

    fn strata(&self) -> BoxFuture<'static, StrataPage> {
        let state = Arc::clone(&self.0);
        async move { crate::strata::page(&state).await }.boxed()
    }

    fn start_strata_job(&self, form: StrataJobForm) -> BoxFuture<'static, Result<(), String>> {
        let state = Arc::clone(&self.0);
        async move { crate::strata::start_job(&state, form).await }.boxed()
    }

    fn set_relay(&self, on: bool) -> BoxFuture<'static, Result<(), String>> {
        let state = Arc::clone(&self.0);
        async move { crate::strata::set_relay(&state, on).await }.boxed()
    }

    fn set_conversation_cache(
        &self,
        keep: bool,
        delete_after_hours: u32,
    ) -> BoxFuture<'static, Result<(), String>> {
        let state = Arc::clone(&self.0);
        async move { crate::strata::set_conversation_cache(&state, keep, delete_after_hours).await }
            .boxed()
    }

    fn cancel_strata_job(&self) -> BoxFuture<'static, Result<(), String>> {
        let state = Arc::clone(&self.0);
        async move { crate::strata::cancel(&state).await }.boxed()
    }

    fn optimization_prompt(&self, model: String) -> BoxFuture<'static, Result<String, String>> {
        let state = Arc::clone(&self.0);
        async move { crate::optimization_prompt::prompt(&state, &model).await }.boxed()
    }

    fn generate_update_summary(&self) -> BoxFuture<'static, Result<(), String>> {
        let state = Arc::clone(&self.0);
        async move { crate::update_summary::generate(&state, BY_UI).await }.boxed()
    }

    fn code_bench(&self, suite: CodeBenchSuite, fresh: bool) -> BoxFuture<'static, CodeBenchPage> {
        let state = Arc::clone(&self.0);
        async move { crate::code_bench::page(&state, suite.into(), fresh).await }.boxed()
    }

    fn start_code_bench(&self, suite: CodeBenchSuite) -> BoxFuture<'static, Result<(), String>> {
        let state = Arc::clone(&self.0);
        async move { crate::code_bench::start(&state, suite.into()).await }.boxed()
    }

    fn start_code_bench_all(
        &self,
        suite: CodeBenchSuite,
    ) -> BoxFuture<'static, Result<(), String>> {
        let state = Arc::clone(&self.0);
        async move { crate::code_bench::start_all(&state, suite.into()).await }.boxed()
    }

    fn cancel_code_bench(&self, suite: CodeBenchSuite) -> BoxFuture<'static, Result<(), String>> {
        let state = Arc::clone(&self.0);
        async move { crate::code_bench::cancel(&state, suite.into()).await }.boxed()
    }

    fn judge_models(&self) -> BoxFuture<'static, Result<Vec<String>, String>> {
        let state = Arc::clone(&self.0);
        async move { crate::code_bench::judge::models(&state).await }.boxed()
    }

    fn delete_benchmark_run(&self, benchmark: BenchmarkKind, id: u64) -> Result<(), String> {
        let deleted = match benchmark {
            BenchmarkKind::Speed => self.0.strata.benchmarks.delete(id),
            BenchmarkKind::Code => self.0.code_bench.delete(code_bench::Suite::Code, id),
            BenchmarkKind::Extended => self.0.code_bench.delete(code_bench::Suite::Extended, id),
        }?;
        deleted.then_some(()).ok_or_else(|| NO_RUN.to_string())
    }

    fn delete_benchmark_model(&self, benchmark: BenchmarkKind, model: &str) -> Result<(), String> {
        let info = self.0.strata.last_info().ok_or_else(|| {
            String::from(
                "Which models are installed is not known. Open the Strata page while the PC is awake.",
            )
        })?;
        if info.models.iter().any(|m| m.id == model) {
            return Err(format!(
                "{model} is installed. Delete its runs one by one, or remove the model first."
            ));
        }
        let deleted = match benchmark {
            BenchmarkKind::Speed => self.0.strata.benchmarks.delete_model(model),
            BenchmarkKind::Code => self
                .0
                .code_bench
                .delete_model(code_bench::Suite::Code, model),
            BenchmarkKind::Extended => self
                .0
                .code_bench
                .delete_model(code_bench::Suite::Extended, model),
        }?;
        deleted.then_some(()).ok_or_else(|| NO_RUNS.to_string())
    }

    fn pc_setup_command(&self, host: &str) -> Result<PcSetupCommand, String> {
        self.0.pc_setup.command(host)
    }

    fn update_pc_service(&self) -> BoxFuture<'static, Result<(), String>> {
        let state = Arc::clone(&self.0);
        // In its own task: a page closed before the PC service answers drops
        // this call, and the update must still go through and record its
        // answer (the PC service may be swapping its program by then).
        async move {
            tokio::spawn(async move { crate::pc_setup::update(&state, BY_UI).await })
                .await
                .unwrap_or_else(|e| Err(format!("The update stopped: {e}")))
        }
        .boxed()
    }

    fn history(&self, range: String) -> BoxFuture<'static, HistoryView> {
        let state = Arc::clone(&self.0);
        async move { crate::history::view(&state, &range).await }.boxed()
    }

    fn transport_check(&self) -> BoxFuture<'static, TransportCheckView> {
        let state = Arc::clone(&self.0);
        async move {
            let saving = state.cfg().save_broken_bodies;
            state.transport.view(saving).await
        }
        .boxed()
    }

    fn broken_body(&self, id: u64) -> BoxFuture<'static, Option<Vec<u8>>> {
        let state = Arc::clone(&self.0);
        async move { state.transport.body(id).await }.boxed()
    }

    fn delete_broken_bodies(&self) -> BoxFuture<'static, Result<(), String>> {
        let state = Arc::clone(&self.0);
        async move { state.transport.delete_bodies().await }.boxed()
    }
}

impl UiBackend {
    /// Saving broken bodies is off: none stays saved.
    fn settle_broken_bodies(&self) {
        if self.0.cfg().save_broken_bodies {
            return;
        }
        // At once, so the saved answer means they are gone: one quick write.
        if let Err(e) = self.0.transport.delete_bodies_now() {
            tracing::warn!("{e}");
        }
    }
}

fn key_info(k: KeyInfo) -> ApiKeyInfo {
    ApiKeyInfo {
        name: k.name,
        prefix: k.prefix,
        created: k.created,
        last_used: k.last_used,
        created_text: clock::local_text(k.created),
        last_used_text: k.last_used.map(clock::local_text),
        model_name: model_name_for_ui(k.model_name),
    }
}

fn model_name_for_ui(model_name: ModelName) -> KeyModelName {
    match model_name {
        ModelName::Global => KeyModelName::Global,
        ModelName::Hide => KeyModelName::Hide,
        ModelName::Show => KeyModelName::Show,
    }
}

fn model_name_from_ui(model_name: KeyModelName) -> ModelName {
    match model_name {
        KeyModelName::Global => ModelName::Global,
        KeyModelName::Hide => ModelName::Hide,
        KeyModelName::Show => ModelName::Show,
    }
}
