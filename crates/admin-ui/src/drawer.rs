//! The settings drawer: one door from the sidebar's foot to every setting,
//! an accordion of groups. A group unfolds on its head; at most one is open,
//! so at most one Strata provider is alive and its page is fetched only for
//! the group on screen. Groups are addressable by fragment (`/admin#models`),
//! so a link from anywhere lands on its group.

use leptos::prelude::*;

use crate::{
    access::AccessPage,
    icons::Icon,
    pc_setup::PcSetupTab,
    settings::SystemPage,
    strata::{ConnectionTab, ModelsTab, StrataProvider, VersionTab},
    transport::TransportTab,
};

/// A group of settings in the drawer. The order is the order in the drawer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Models,
    Access,
    Pc,
    Connection,
    Transport,
    System,
}

impl Group {
    pub const ALL: [Group; 6] = [
        Self::Models,
        Self::Access,
        Self::Pc,
        Self::Connection,
        Self::Transport,
        Self::System,
    ];

    /// The fragment that addresses this group in the URL.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Models => "models",
            Self::Access => "access",
            Self::Pc => "pc",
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
            Self::Models => Icon::Layers,
            Self::Access => Icon::KeyRound,
            Self::Pc => Icon::Server,
            Self::Connection => Icon::Wifi,
            Self::Transport => Icon::Shield,
            Self::System => Icon::Sliders,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Models => "Models",
            Self::Access => "Access",
            Self::Pc => "PC",
            Self::Connection => "Connection",
            Self::Transport => "Transport",
            Self::System => "System",
        }
    }

    /// The group's body, mounted only while the group is open.
    fn body(self) -> AnyView {
        match self {
            Self::Models => view! { <StrataProvider><ModelsTab /></StrataProvider> }.into_any(),
            Self::Access => view! { <AccessPage /> }.into_any(),
            Self::Pc => view! { <PcSetupTab /> }.into_any(),
            Self::Connection => {
                view! { <StrataProvider><VersionTab /><ConnectionTab /></StrataProvider> }
                    .into_any()
            }
            Self::Transport => view! { <TransportTab /> }.into_any(),
            Self::System => view! { <SystemPage /> }.into_any(),
        }
    }
}

/// Which group is open; `None` closes the drawer. Provided by the frame, so
/// anything under it can send the user to a group — the overview's update
/// strip opens the PC group, for instance.
#[derive(Clone, Copy)]
pub struct DrawerState {
    open: RwSignal<Option<Group>>,
}

impl Default for DrawerState {
    fn default() -> Self {
        Self::new()
    }
}

impl DrawerState {
    /// The drawer's state, hydrated from the URL's fragment: a page loaded
    /// with `#models` shows the Models group at once.
    pub fn new() -> Self {
        let open = RwSignal::new(None);
        #[cfg(feature = "hydrate")]
        {
            use wasm_bindgen::JsCast;
            use wasm_bindgen::closure::Closure;
            let Some(window) = web_sys::window() else {
                return Self { open };
            };
            // The fragment opens the drawer only after the hydration pass:
            // the server never sees a fragment, so it rendered the drawer
            // closed, and a signal set here would render the open drawer
            // where the page stands — which tachys reads as a mismatch and
            // panics over. One tick later the same read updates the page
            // the ordinary way.
            let opener = Closure::once(move || open.set(current_group()));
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
                let next = current_group();
                if open.get_untracked() != next {
                    open.set(next);
                }
            })
                as Box<dyn FnMut()>));
            let escape = send_wrapper::SendWrapper::new(Closure::wrap(Box::new(
                move |ev: web_sys::KeyboardEvent| {
                    if ev.key() == "Escape" && open.get_untracked().is_some() {
                        open.set(None);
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
        Self { open }
    }

    /// Opens the drawer on `group`.
    pub fn open(&self, group: Group) {
        self.open.set(Some(group));
        write_hash(Some(group));
    }

    /// Closes the drawer and its open group.
    pub fn close(&self) {
        self.open.set(None);
        write_hash(None);
    }

    /// Opens `group`, or closes the drawer when it is the open one.
    pub fn toggle(&self, group: Group) {
        if self.open.get() == Some(group) {
            self.close();
        } else {
            self.open(group);
        }
    }

    /// Whether `group`'s body is mounted.
    pub fn is_open(&self, group: Group) -> bool {
        self.open.get() == Some(group)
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

/// The drawer over the page: a scrim that dims it, and the accordion. Both
/// mount only while a group is open, so a closed drawer keeps nothing alive.
#[component]
pub fn Drawer() -> impl IntoView {
    let state = expect_context::<DrawerState>();
    move || {
        state.open.get().map(|_| view! {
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

/// One group of the drawer: its head unfolds the body, and closing it — by
/// opening another group or by the drawer — unmounts the body again.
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
