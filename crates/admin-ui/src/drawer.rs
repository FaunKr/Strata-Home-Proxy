//! The settings drawer: one door from the sidebar's foot to the proxy's own
//! settings, an accordion of groups. A group unfolds on its head; at most one
//! is open, so at most one Strata provider is alive and its page is fetched
//! only for the group on screen. Groups are addressable by fragment
//! (`/admin#access`), so a link from anywhere lands on its group. Models and
//! the PC are not settings of the proxy; they are pages of their own
//! (`/admin/strata` and `/admin/pc`) and are not in here.

use leptos::prelude::*;

use crate::{
    access::AccessPage,
    icons::Icon,
    settings::SystemPage,
    strata::{ConnectionTab, StrataProvider, VersionTab},
    transport::TransportTab,
};

/// A group of settings in the drawer. The order is the order in the drawer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Access,
    Connection,
    Transport,
    System,
}

impl Group {
    pub const ALL: [Group; 4] = [
        Self::Access,
        Self::Connection,
        Self::Transport,
        Self::System,
    ];

    /// The fragment that addresses this group in the URL.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Access => "access",
            Self::Connection => "connection",
            Self::Transport => "transport",
            Self::System => "system",
        }
    }

    /// The group a fragment names, if any.
    pub fn from_slug(slug: &str) -> Option<Group> {
        Self::ALL.into_iter().find(|g| g.slug() == slug)
    }

    fn icon(self) -> Icon {
        match self {
            Self::Access => Icon::KeyRound,
            Self::Connection => Icon::Wifi,
            Self::Transport => Icon::Shield,
            Self::System => Icon::Sliders,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Access => "Access",
            Self::Connection => "Connection",
            Self::Transport => "Transport",
            Self::System => "System",
        }
    }

    /// The group's body, mounted only while the group is open.
    fn body(self) -> AnyView {
        match self {
            Self::Access => view! { <AccessPage /> }.into_any(),
            Self::Connection => {
                view! { <StrataProvider><VersionTab /><ConnectionTab /></StrataProvider> }
                    .into_any()
            }
            Self::Transport => view! { <TransportTab /> }.into_any(),
            Self::System => view! { <SystemPage /> }.into_any(),
        }
    }
}

/// Whether the drawer stands, and which group unfolds in it. Provided by the
/// frame, so anything under it can open the drawer; a fragment in the URL
/// unfolds its group.
#[derive(Clone, Copy)]
pub struct DrawerState {
    open: RwSignal<bool>,
    expanded: RwSignal<Option<Group>>,
}

impl Default for DrawerState {
    fn default() -> Self {
        Self::new()
    }
}

impl DrawerState {
    /// The drawer's state, hydrated from the URL's fragment: a page loaded
    /// with `#access` shows the Access group at once.
    pub fn new() -> Self {
        let open = RwSignal::new(false);
        let expanded = RwSignal::new(None);
        #[cfg(feature = "hydrate")]
        {
            use wasm_bindgen::JsCast;
            use wasm_bindgen::closure::Closure;
            let Some(window) = web_sys::window() else {
                return Self { open, expanded };
            };
            // The fragment opens the drawer only after the hydration pass:
            // the server never sees a fragment, so it rendered the drawer
            // closed, and a signal set here would render the open drawer
            // where the page stands — which tachys reads as a mismatch and
            // panics over. One tick later the same read updates the page
            // the ordinary way.
            let opener = Closure::once(move || follow_hash(&open, &expanded));
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                opener.as_ref().unchecked_ref(),
                0,
            );
            opener.forget();
            // The closures are not Send; SendWrapper lets the cleanup own them.
            let hash_changed = send_wrapper::SendWrapper::new(Closure::wrap(Box::new(move || {
                // The back/forward buttons and fragment links land here; a
                // fragment the drawer itself wrote fires no event, so this
                // never loops.
                follow_hash(&open, &expanded);
            })
                as Box<dyn FnMut()>));
            let escape = send_wrapper::SendWrapper::new(Closure::wrap(Box::new(
                move |ev: web_sys::KeyboardEvent| {
                    if ev.key() == "Escape" && open.get_untracked() {
                        open.set(false);
                        expanded.set(None);
                        write_hash(None);
                    }
                },
            )
                as Box<dyn FnMut(web_sys::KeyboardEvent)>));
            let _ = window.add_event_listener_with_callback(
                "hashchange",
                hash_changed.as_ref().unchecked_ref(),
            );
            let _ =
                window.add_event_listener_with_callback("keydown", escape.as_ref().unchecked_ref());
            on_cleanup(move || {
                if let Some(window) = web_sys::window() {
                    let _ = window.remove_event_listener_with_callback(
                        "hashchange",
                        hash_changed.as_ref().unchecked_ref(),
                    );
                    let _ = window.remove_event_listener_with_callback(
                        "keydown",
                        escape.as_ref().unchecked_ref(),
                    );
                }
            });
        }
        Self { open, expanded }
    }

    /// Opens the drawer from the sidebar's foot, every group folded: the
    /// settings' own door, not a link's.
    pub fn show(&self) {
        self.open.set(true);
        self.expanded.set(None);
        write_hash(None);
    }

    /// Closes the drawer and folds its group.
    pub fn close(&self) {
        self.open.set(false);
        self.expanded.set(None);
        write_hash(None);
    }

    /// Unfolds `group`, or folds it again when it is the open one; the drawer
    /// stands either way.
    pub fn toggle(&self, group: Group) {
        if self.expanded.get() == Some(group) {
            self.expanded.set(None);
            write_hash(None);
        } else {
            self.expanded.set(Some(group));
            write_hash(Some(group));
        }
    }

    /// Whether `group` is the unfolded one.
    pub fn is_open(&self, group: Group) -> bool {
        self.expanded.get() == Some(group)
    }
}

/// Brings the drawer in line with the URL's fragment: one the drawer does not
/// name closes it, one it names opens it on that group.
#[cfg(feature = "hydrate")]
fn follow_hash(open: &RwSignal<bool>, expanded: &RwSignal<Option<Group>>) {
    let next = current_group();
    if open.get_untracked() != next.is_some() {
        open.set(next.is_some());
    }
    if expanded.get_untracked() != next {
        expanded.set(next);
    }
}

/// The group the URL's fragment names.
#[cfg(feature = "hydrate")]
fn current_group() -> Option<Group> {
    let hash = web_sys::window()
        .and_then(|w| w.location().hash().ok())
        .unwrap_or_default();
    Group::from_slug(hash.trim_start_matches('#'))
}

/// Puts the fragment on the current path without a history entry and without
/// a `hashchange` event, so the state's own listener does not run for writes
/// it made itself.
#[cfg(feature = "hydrate")]
fn write_hash(group: Option<Group>) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(path) = window.location().pathname() else {
        return;
    };
    let url = match group {
        Some(group) => format!("{path}#{}", group.slug()),
        None => path,
    };
    if let Ok(history) = window.history() {
        let _ = history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&url));
    }
}

#[cfg(not(feature = "hydrate"))]
fn write_hash(_group: Option<Group>) {}

/// The drawer over the page: a scrim that dims it, and the accordion. It
/// mounts only while it stands, so a closed drawer keeps nothing alive.
#[component]
pub fn Drawer() -> impl IntoView {
    let state = expect_context::<DrawerState>();
    move || {
        state.open.get().then(|| view! {
            <div
                class="scrim"
                aria-hidden="true"
                on:click=move |_| state.close()
            ></div>
            <aside class="drawer" aria-label="Settings">
                <div class="dhead">
                    <h3>"Settings"</h3>
                    <button class="dclose" title="Close settings" on:click=move |_| state.close()>
                        <Icon icon=Icon::ChevronRight size=14 />
                    </button>
                </div>
                <div class="dbody">
                    {Group::ALL
                        .into_iter()
                        .map(|group| view! { <DGroup group /> })
                        .collect_view()}
                </div>
            </aside>
        })
    }
}

/// One group of the drawer: its head unfolds the body, and folding it — by
/// opening another group, by its own head or by the drawer — unmounts the
/// body again.
#[component]
fn DGroup(group: Group) -> impl IntoView {
    let state = expect_context::<DrawerState>();
    let open = move || state.is_open(group);
    view! {
        <div class="dgroup" class:open=open>
            <button
                class="dghead"
                aria-expanded=move || if open() { "true" } else { "false" }
                on:click=move |_| state.toggle(group)
            >
                <Icon icon=group.icon() size=16 />
                <b>{group.name()}</b>
                <span class="chev"><Icon icon=Icon::ChevronDown size=14 /></span>
            </button>
            {move || open().then(|| view! { <div class="dgbody">{group.body()}</div> })}
        </div>
    }
}
