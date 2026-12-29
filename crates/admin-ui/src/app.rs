//! The frame around the pages: routes, login, header and navigation.

use leptos::prelude::*;
use leptos_meta::{MetaTags, Stylesheet, Title, provide_meta_context};
use leptos_router::{
    components::{A, Outlet, ParentRoute, Redirect, Route, Router, Routes},
    path,
};

use crate::{
    access::AccessPage,
    api::{ChangePassword, Login, Logout, Session, error_text, get_session},
    confirm::{Confirm, ConfirmDialog},
    drawer::{Drawer, DrawerState},
    history::HistoryPage,
    icons::Icon,
    labels::{pc_badge, strata_badge},
    overview::{Live, OverviewPage},
    pc_setup::PcSetupTab,
    requests::RequestsTab,
    settings::SystemPage,
    strata::{BenchmarksTab, ConnectionTab, ModelsTab, StrataProvider, VersionTab},
    strata_output::OutputTab,
    transport::TransportTab,
};

/// The HTML page around the app.
pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <link rel="icon" href="/admin/favicon.svg" type="image/svg+xml" />
                <link rel="apple-touch-icon" href="/admin/apple-touch-icon.png" />
                <HydrationScripts options />
                <MetaTags />
            </head>
            <body>
                <App />
            </body>
        </html>
    }
}

/// Actions that change the session; the session is fetched again after each.
#[derive(Clone, Copy)]
pub struct SessionActions {
    login: ServerAction<Login>,
    pub logout: ServerAction<Logout>,
    pub change: ServerAction<ChangePassword>,
}

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();
    let actions = SessionActions {
        login: ServerAction::new(),
        logout: ServerAction::new(),
        change: ServerAction::new(),
    };
    provide_context(actions);
    let session = SessionResource(Resource::new(
        move || {
            (
                actions.login.version().get(),
                actions.logout.version().get(),
                actions.change.version().get(),
            )
        },
        |_| get_session(),
    ));
    provide_context(session);
    view! {
        <Stylesheet id="admin" href="/admin/pkg/admin-ui.css" />
        // The code benchmark's runner recognises the proxy by this title
        // (PROXY_MARK in tools/code-bench/runner.py).
        <Title text="Strata Proxy" />
        <Router>
            <Routes fallback=NotFound>
                <ParentRoute path=path!("/admin") view=Layout>
                    <Route path=path!("") view=OverviewPage />
                    <Route path=path!("requests") view=RequestsTab />
                    <Route path=path!("output") view=OutputTab />
                    <Route path=path!("history") view=HistoryPage />
                    // Models, Benchmarks, the PC and Access are pages of
                    // their own, not settings of the proxy; the other old
                    // addresses became drawer groups or live sidebar pages,
                    // and the addresses keep working. A settings address
                    // carries its group's content in the main column, so a
                    // bookmark and a fetch without JavaScript land on the
                    // content, not on an empty shell; a live address
                    // redirects to the page that lives on.
                    <Route
                        path=path!("pc")
                        view=|| view! {
                            <div class="page-head">
                                <h1>"PC"</h1>
                                <p class="lead">"The PC service, and how the proxy wakes your PC and lets it sleep."</p>
                            </div>
                            <PcSetupTab />
                        }
                    />
                    <Route
                        path=path!("pc/history")
                        view=|| view! { <Redirect path="/admin/history" /> }
                    />
                    <Route
                        path=path!("strata")
                        view=|| view! {
                            <div class="page-head">
                                <h1>"Models"</h1>
                                <p class="lead">"The engine on your PC that runs the models."</p>
                            </div>
                            <StrataProvider>
                                <ModelsTab />
                            </StrataProvider>
                        }
                    />
                    <Route
                        path=path!("benchmarks")
                        view=|| view! {
                            <div class="page-head">
                                <h1>"Benchmarks"</h1>
                                <p class="lead">"Each model's latest benchmark result, its earlier runs, and the comparison of them all."</p>
                            </div>
                            <StrataProvider>
                                <BenchmarksTab />
                            </StrataProvider>
                        }
                    />
                    <Route
                        path=path!("strata/output")
                        view=|| view! { <Redirect path="/admin/output" /> }
                    />
                    <Route
                        path=path!("strata/version")
                        view=|| view! {
                            <LegacyPage heading="Strata">
                                <StrataProvider>
                                    <VersionTab />
                                </StrataProvider>
                            </LegacyPage>
                        }
                    />
                    <Route
                        path=path!("strata/connection")
                        view=|| view! {
                            <LegacyPage heading="Strata">
                                <StrataProvider>
                                    <ConnectionTab />
                                </StrataProvider>
                            </LegacyPage>
                        }
                    />
                    <Route
                        path=path!("strata/requests")
                        view=|| view! { <Redirect path="/admin/requests" /> }
                    />
                    <Route
                        path=path!("strata/transport")
                        view=|| view! {
                            <LegacyPage heading="Strata">
                                <TransportTab />
                            </LegacyPage>
                        }
                    />
                    <Route
                        path=path!("access")
                        view=|| view! {
                            <div class="page-head">
                                <h1>"Access"</h1>
                            </div>
                            <AccessPage />
                        }
                    />
                    <Route
                        path=path!("system")
                        view=|| view! {
                            <LegacyPage heading="System">
                                <SystemPage />
                            </LegacyPage>
                        }
                    />
                </ParentRoute>
            </Routes>
        </Router>
    }
}

/// The current session, fetched again after login, logout and password change.
#[derive(Clone, Copy)]
struct SessionResource(Resource<Result<Session, ServerFnError>>);

/// Every page under `/admin`: the frame for a logged-in user with an own
/// password; otherwise the login or the "set a new password" form.
#[component]
fn Layout() -> impl IntoView {
    let session = expect_context::<SessionResource>().0;
    view! {
        <Transition fallback=|| view! { <p class="auth">"Loading …"</p> }>
            {move || Suspend::new(async move {
                match session.await {
                    Ok(Session::Ready) => view! { <Frame /> }.into_any(),
                    Ok(Session::MustChange) => view! { <FirstPassword /> }.into_any(),
                    Ok(Session::Anonymous) => view! { <LoginForm /> }.into_any(),
                    Err(e) => {
                        view! {
                            <AuthCard>
                                <p class="error">{error_text(&e)}</p>
                            </AuthCard>
                        }
                            .into_any()
                    }
                }
            })}
        </Transition>
    }
}

/// Header with the live state, the sidebar, and the page. The
/// overview stream is opened here once and shared with the pages. Settings
/// live behind the trigger at the sidebar's foot, in the drawer.
#[component]
fn Frame() -> impl IntoView {
    let live = Live::follow();
    provide_context(live);
    let confirm = Confirm::provide();
    let drawer = DrawerState::new();
    provide_context(drawer);
    // The sidebar folds into the icon rail; the fold is this visit's, not a
    // setting.
    let collapsed = RwSignal::new(false);
    let pc = move || live.overview.with(|o| o.as_ref().map(|o| pc_badge(o.pc)));
    let strata = move || live.overview.with(|o| o.as_ref().map(strata_badge));
    view! {
        <div class="shell" class:r5-collapsed=move || collapsed.get()>
            <header class="topbar">
                <a href="/admin" class="brand">
                    <Brand />
                </a>
                <div class="sp"></div>
                <div class="badges" aria-live="polite">
                    <StateBadge what="PC" state=Signal::derive(pc) />
                    <StateBadge what="Strata" state=Signal::derive(strata) />
                </div>
            </header>
            <Sidebar live collapsed />
            <main class="content">
                <div class="page">
                    <Outlet />
                </div>
            </main>
            <Drawer />
            <ConfirmDialog confirm />
        </div>
    }
}

/// The sidebar: every page of the proxy but the settings, under two bands —
/// the live views and the management ones — and at the foot the door to
/// settings, the versions, and the fold into the icon rail.
#[component]
fn Sidebar(live: Live, collapsed: RwSignal<bool>) -> impl IntoView {
    let drawer = expect_context::<DrawerState>();
    let pc_service = move || {
        live.overview.with(|o| {
            o.as_ref()
                .and_then(|o| o.pc_service.as_ref())
                .and_then(|s| s.version.clone())
        })
    };
    view! {
        <aside class="sidebar" aria-label="Main">
            <div class="nav">
                <div class="band">"Live"</div>
                <NavItem href="/admin" icon=Icon::Grid label="Overview" exact=true />
                <NavItem href="/admin/requests" icon=Icon::Activity label="Requests" />
                <NavItem href="/admin/strata" icon=Icon::Layers label="Models" exact=true />
                <NavItem href="/admin/benchmarks" icon=Icon::Gauge label="Benchmarks" />
                <NavItem href="/admin/output" icon=Icon::Terminal label="Output" />
                <NavItem href="/admin/history" icon=Icon::History label="History" />
                <div class="band">"Management"</div>
                <NavItem href="/admin/pc" icon=Icon::Server label="PC" exact=true />
                <NavItem href="/admin/access" icon=Icon::KeyRound label="Access" />
            </div>
            <div class="sidefoot">
                <button
                    type="button"
                    class="sidetrigger"
                    title="Open settings"
                    attr:data-label="Settings"
                    on:click=move |_| drawer.show()
                >
                    <Icon icon=Icon::Sliders size=17 />
                    <span>"Settings"</span>
                    <span class="chev"><Icon icon=Icon::ChevronRight size=14 /></span>
                </button>
                <div class="tiny muted sidever">
                    "Proxy " {env!("CARGO_PKG_VERSION")}
                    {move || pc_service().map(|v| format!(" · PC service {v}"))}
                </div>
                <button
                    type="button"
                    class="sidetoggle"
                    title=move || {
                        if collapsed.get() { "Expand the sidebar" } else { "Collapse to the icon rail" }
                    }
                    attr:data-label=move || if collapsed.get() { "Expand" } else { "Collapse" }
                    on:click=move |_| collapsed.update(|c| *c = !*c)
                >
                    <span class="chev"><Icon icon=Icon::ChevronLeft size=15 /></span>
                    <span>{move || if collapsed.get() { "Expand" } else { "Collapse" }}</span>
                </button>
            </div>
        </aside>
    }
}

#[component]
fn Brand() -> impl IntoView {
    view! {
        <span class="bm">"S"</span>
        <span class="brand-name">"Strata Home Proxy"</span>
    }
}

/// "PC · Awake" as a colored pill that leads to the overview; "…" until the
/// first overview arrived.
#[component]
fn StateBadge(
    what: &'static str,
    state: Signal<Option<(&'static str, &'static str)>>,
) -> impl IntoView {
    let text = move || format!("{what} · {}", state.get().map_or("…", |(text, _)| text));
    let class = move || {
        format!(
            "badge {}",
            state.get().map_or("is-idle", |(_, class)| class)
        )
    };
    view! {
        <a href="/admin" class=class>
            <span class="dot"></span>
            {text}
        </a>
    }
}

#[component]
fn NavItem(
    href: &'static str,
    icon: Icon,
    label: &'static str,
    #[prop(optional)] exact: bool,
) -> impl IntoView {
    view! {
        <A
            href=href
            exact=exact
            attr:class="navbtn"
            attr:data-label=label
            attr:aria-label=label
        >
            <Icon icon=icon size=17 />
            <span>{label}</span>
        </A>
    }
}

/// An old settings address: the content its drawer group holds, in the main
/// column under the heading the page used to carry. The drawer stays the one
/// door from the sidebar; an address only spares a bookmark (and a fetch
/// without JavaScript) the round trip through it.
#[component]
fn LegacyPage(heading: &'static str, children: Children) -> impl IntoView {
    view! {
        <div class="page-head">
            <h1>{heading}</h1>
        </div>
        {children()}
    }
}

/// A card on its own, for the pages before login.
#[component]
fn AuthCard(children: Children) -> impl IntoView {
    view! {
        <div class="auth">
            <div class="card auth-card">
                <div class="brand">
                    <Brand />
                </div>
                {children()}
            </div>
        </div>
    }
}

#[component]
fn NotFound() -> impl IntoView {
    view! {
        <AuthCard>
            <h1>"Not found"</h1>
            <p class="hint">"There is no page at this address."</p>
            <a class="button" href="/admin">
                "Go to the overview"
            </a>
        </AuthCard>
    }
}

/// Shows the error of an action's last run, if any.
pub fn action_error(
    value: impl Get<Value = Option<Result<(), ServerFnError>>> + Send + Sync + 'static,
) -> impl IntoView {
    move || {
        value
            .get()
            .and_then(|r| r.err())
            .map(|e| view! { <p class="error" role="alert">{error_text(&e)}</p> })
    }
}

#[component]
fn LoginForm() -> impl IntoView {
    let login = expect_context::<SessionActions>().login;
    view! {
        <AuthCard>
            <h1>"Sign in"</h1>
            <ActionForm action=login attr:class="stack">
                <div>
                    <label for="password">"Password"</label>
                    <input
                        id="password"
                        type="password"
                        name="password"
                        autocomplete="current-password"
                        required
                    />
                </div>
                {action_error(login.value())}
                <button type="submit" class="full">
                    "Sign in"
                </button>
            </ActionForm>
        </AuthCard>
    }
}

#[component]
pub fn PasswordFields() -> impl IntoView {
    view! {
        <div>
            <label for="current">"Current password"</label>
            <input id="current" type="password" name="current" autocomplete="current-password" required />
        </div>
        <div>
            <label for="new">"New password"</label>
            <input id="new" type="password" name="new" autocomplete="new-password" minlength="8" required />
            <p class="hint">"At least 8 characters."</p>
        </div>
        <div>
            <label for="repeat">"Repeat new password"</label>
            <input id="repeat" type="password" name="repeat" autocomplete="new-password" minlength="8" required />
        </div>
    }
}

/// After the first login with the default password: nothing else works until
/// it is changed.
#[component]
fn FirstPassword() -> impl IntoView {
    let change = expect_context::<SessionActions>().change;
    view! {
        <AuthCard>
            <h1>"Set a new password"</h1>
            <p class="warning">
                "You are signed in with the default password. Set your own before you continue."
            </p>
            <ActionForm action=change attr:class="stack">
                <PasswordFields />
                {action_error(change.value())}
                <button type="submit" class="full">
                    "Save password"
                </button>
            </ActionForm>
        </AuthCard>
    }
}
