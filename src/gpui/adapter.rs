//! The root view that connects the Inertia client to GPUI.

use std::rc::Rc;
use std::time::Instant;

use futures::StreamExt;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, Styled,
    Task, WeakEntity, Window, div,
};
use serde_json::{Map, Value};

use super::registry::{MountedPage, PageRegistry, RegistryError};
use crate::forms::Errors;
use crate::navigation::{
    Client, PageUpdate, ScrollMergeIntent, VisitError, VisitOptions, VisitOutcome,
};
use crate::protocol::Page;
use crate::realtime::{Connector, LiveSubscriptions, Realtime, RealtimeConfig, RealtimeEvent};

/// Where the application stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// No visit in flight.
    Idle,
    /// A navigation is in flight.
    Loading,
    /// The last navigation failed; the previous page (if any) stays mounted.
    Failed(String),
}

/// Events published by [`InertiaApp`]; subscribe with `cx.subscribe`.
#[derive(Debug, Clone)]
pub enum InertiaEvent {
    /// A page was installed.
    Navigated {
        /// The component.
        component: String,
        /// The URL.
        url: String,
    },
    /// The visit carried flash data (show a toast, a notification...).
    Flash(Map<String, Value>),
    /// The visit failed validation.
    ValidationFailed(Errors),
    /// The server sent the user outside the application. Nothing is opened
    /// automatically: call `cx.open_url` if that's what the application wants.
    External(url::Url),
    /// A visit failed.
    Failed(VisitError),
    /// No view is registered for the component the server sent.
    UnknownComponent(String),
    /// Something happened on the realtime connection (a broadcast event,
    /// a refused channel, a lost connection...). Live props reload by
    /// themselves; this is for toasts, presence, status indicators.
    Realtime(RealtimeEvent),
}

type TitleFn = Box<dyn Fn(&Page) -> Option<String>>;

/// The root view of an Inertia application: renders the current page's
/// view and runs visits without blocking the UI thread.
///
/// Network futures run on the transport's threads and only hold the
/// [`Client`] (no GPUI handle); results come back to GPUI's foreground
/// executor, which checks the entity still exists before applying them.
pub struct InertiaApp {
    client: Client,
    registry: Rc<PageRegistry>,
    mounted: Option<MountedPage>,
    status: Status,
    navigation: Option<Task<Result<VisitOutcome, VisitError>>>,
    background: Vec<Task<()>>,
    title: Option<TitleFn>,
    realtime: Option<Realtime>,
    realtime_tasks: Vec<Task<()>>,
    live: LiveSubscriptions,
}

impl EventEmitter<InertiaEvent> for InertiaApp {}

impl InertiaApp {
    /// Create the root view.
    pub fn new(client: Client, registry: PageRegistry) -> Self {
        Self {
            client,
            registry: Rc::new(registry),
            mounted: None,
            status: Status::Idle,
            navigation: None,
            background: Vec::new(),
            title: None,
            realtime: None,
            realtime_tasks: Vec::new(),
            live: LiveSubscriptions::default(),
        }
    }

    /// Set the window title from each page (the native `document.title`).
    pub fn with_title(mut self, title: impl Fn(&Page) -> Option<String> + 'static) -> Self {
        self.title = Some(Box::new(title));
        self
    }

    /// The client.
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// The status.
    pub fn status(&self) -> &Status {
        &self.status
    }

    /// The component currently mounted.
    pub fn component(&self) -> Option<&str> {
        self.mounted
            .as_ref()
            .map(|mounted| mounted.component.as_str())
    }

    /// The mounted page view.
    pub fn mounted(&self) -> Option<&MountedPage> {
        self.mounted.as_ref()
    }

    /// The realtime connection, once [`InertiaApp::connect_realtime`] was called.
    pub fn realtime(&self) -> Option<&Realtime> {
        self.realtime.as_ref()
    }

    /// Receive live props: the app listens to the channels of each page's
    /// live props, and reloads the props an event refreshes (in the
    /// background, throttled). Every realtime event is also published as
    /// [`InertiaEvent::Realtime`]. The connection lives as long as the app;
    /// calling this again replaces it.
    pub fn connect_realtime(
        &mut self,
        config: RealtimeConfig,
        connector: impl Connector,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (realtime, mut events, driver) = Realtime::new(config, self.client.clone(), connector);
        let driver = cx.background_spawn(driver);
        let listen = cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.next().await {
                let applied =
                    this.update_in(cx, |this, window, cx| this.on_realtime(event, window, cx));
                if applied.is_err() {
                    break;
                }
            }
        });

        if let Some(page) = self.client.page() {
            self.live.refresh(&page);
        }
        realtime.follow_plan(&self.live);
        self.realtime = Some(realtime);
        self.realtime_tasks = vec![driver, listen];
    }

    /// [`InertiaApp::connect_realtime`] to a Reverb server (`ws://host:port`)
    /// with the tokio-tungstenite connector.
    #[cfg(feature = "websocket")]
    pub fn connect_reverb(
        &mut self,
        server: &str,
        app_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), crate::realtime::RealtimeError> {
        let config = RealtimeConfig::reverb(server, app_key)
            .map_err(|error| crate::realtime::RealtimeError::Connect(error.to_string()))?;
        let connector = crate::realtime::TungsteniteConnector::new()
            .map_err(|error| crate::realtime::RealtimeError::Connect(error.to_string()))?;
        self.connect_realtime(config, connector, window, cx);
        Ok(())
    }

    fn on_realtime(&mut self, event: RealtimeEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let RealtimeEvent::Broadcast(broadcast) = &event {
            if let Some(options) =
                self.live
                    .on_event(&broadcast.channel, &broadcast.event, Instant::now())
            {
                tracing::debug!(event = broadcast.event, props = ?options.only, "live props reload");
                self.reload(options, window, cx).detach();
            }
        }
        cx.emit(InertiaEvent::Realtime(event));
    }

    /// A handle pages use to navigate.
    pub fn navigator(&self, cx: &Context<Self>) -> Navigator {
        Navigator {
            app: cx.entity().downgrade(),
            client: self.client.clone(),
        }
    }

    /// Visit a URL as the current navigation. A new navigation replaces
    /// (and cancels) the previous one.
    pub fn visit(
        &mut self,
        url: &str,
        options: VisitOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = self.visit_with_result(url, options, window, cx);
        self.navigation = Some(task);
    }

    /// Visit a URL and get its outcome (form submissions). Dropping the
    /// task cancels the visit; `detach` it to let it run.
    pub fn visit_with_result(
        &mut self,
        url: &str,
        options: VisitOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<VisitOutcome, VisitError>> {
        if !options.is_async {
            self.status = Status::Loading;
            cx.notify();
        }
        let is_async = options.is_async;
        let optimistic = options.optimistic.is_some();
        let visit = self.client.visit(url, options);
        if optimistic {
            self.show_optimistic(window, cx);
        }

        cx.spawn_in(window, async move |this, cx| {
            let result = visit.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.settle(&result, is_async, optimistic, window, cx)
            });
            result
        })
    }

    /// Reload the current page in the background (partial reloads, polling).
    pub fn reload(
        &mut self,
        options: VisitOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<VisitOutcome, VisitError>> {
        let optimistic = options.optimistic.is_some();
        let reload = self.client.reload(options);
        if optimistic {
            self.show_optimistic(window, cx);
        }
        cx.spawn_in(window, async move |this, cx| {
            let result = reload.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.settle(&result, true, optimistic, window, cx)
            });
            result
        })
    }

    /// Handle a visit's result. When an optimistic visit installed no page,
    /// the view still shows the update: hand it the rolled-back page.
    fn settle(
        &mut self,
        result: &Result<VisitOutcome, VisitError>,
        is_async: bool,
        optimistic: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle(result, is_async, window, cx);
        let installed = matches!(result, Ok(VisitOutcome::Page(_)));
        if optimistic && !installed {
            self.show_current(window, cx);
        }
    }

    /// Hand an optimistic update to the mounted view. Deferred: the view
    /// that started the visit is usually being updated right now.
    fn show_optimistic(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, |this, window, cx| this.show_current(window, cx));
    }

    /// Hand the client's current page (optimistic updates included) to the
    /// mounted view, if it renders that component.
    fn show_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.client.page() else {
            return;
        };
        if let Some(mounted) = &self.mounted
            && mounted.component == page.component
        {
            mounted.update(&page, window, cx);
        }
    }

    /// Load the next (`Append`) or previous (`Prepend`) page of an infinite
    /// scroll prop and merge it into the current page. `None` when there's
    /// no such page.
    pub fn load_scroll_page(
        &mut self,
        prop: &str,
        intent: ScrollMergeIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<VisitOutcome, VisitError>>> {
        let load = self.client.load_scroll_page(prop, intent)?;
        Some(cx.spawn_in(window, async move |this, cx| {
            let result = load.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.handle(&result, true, window, cx)
            });
            result
        }))
    }

    /// Go back in the history, restoring the previous page without a request.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(update) = self.client.back() {
            self.navigation = None;
            self.install(update, window, cx);
        }
    }

    /// Go forward in the history.
    pub fn forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(update) = self.client.forward() {
            self.navigation = None;
            self.install(update, window, cx);
        }
    }

    /// Show the page restored by [`Client::persist_history`] at once, then
    /// reload it in the background: the saved props are only a snapshot.
    ///
    /// ```ignore
    /// match client.persist_history(storage) {
    ///     Ok(Some(update)) => { app.restore(update, window, cx).detach(); }
    ///     _ => app.visit("/", VisitOptions::get(), window, cx),
    /// }
    /// ```
    pub fn restore(
        &mut self,
        update: PageUpdate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<VisitOutcome, VisitError>> {
        self.install(update, window, cx);
        self.reload(VisitOptions::get(), window, cx)
    }

    /// Install a page received outside of [`InertiaApp::visit`] (for
    /// instance a page object embedded at build time).
    pub fn install(&mut self, update: PageUpdate, window: &mut Window, cx: &mut Context<Self>) {
        let page = &update.page;

        let reuse = !update.component_changed
            && self
                .mounted
                .as_ref()
                .is_some_and(|mounted| mounted.component == page.component);

        if reuse {
            if let Some(mounted) = &self.mounted {
                mounted.update(page, window, cx);
            }
        } else {
            // A new component: requests tied to the old page are dropped.
            self.background.clear();
            let navigator = self.navigator(cx);
            match self.registry.mount(page, navigator, window, cx) {
                Ok(mounted) => self.mounted = Some(mounted),
                Err(RegistryError::UnknownComponent(component)) => {
                    tracing::error!(component, "unknown Inertia component");
                    self.mounted = None;
                    self.status = Status::Failed(format!("Unknown page component `{component}`"));
                    cx.emit(InertiaEvent::UnknownComponent(component));
                    cx.notify();
                    return;
                }
            }
        }

        self.live.refresh(page);
        if let Some(realtime) = &self.realtime {
            realtime.follow_plan(&self.live);
        }

        if let Some(title) = self.title.as_ref().and_then(|title| title(page)) {
            window.set_window_title(&title);
        }

        self.status = Status::Idle;
        cx.emit(InertiaEvent::Navigated {
            component: page.component.clone(),
            url: page.url.clone(),
        });
        if !update.flash.is_empty() {
            cx.emit(InertiaEvent::Flash(update.flash.clone()));
        }
        if update.has_errors() {
            cx.emit(InertiaEvent::ValidationFailed(update.errors.clone()));
        }

        for (_, props) in update.deferred {
            let load = self.client.load_deferred(props);
            let task = cx.spawn_in(window, async move |this, cx| {
                let result = load.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.handle(&result, true, window, cx)
                });
            });
            self.background.push(task);
        }

        cx.notify();
    }

    /// Keep a background task alive as long as the current page is mounted.
    pub fn keep_while_mounted(&mut self, task: Task<()>) {
        self.background.push(task);
    }

    fn handle(
        &mut self,
        result: &Result<VisitOutcome, VisitError>,
        is_async: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(VisitOutcome::Page(update)) => self.install((**update).clone(), window, cx),
            Ok(VisitOutcome::External(url)) => {
                if !is_async {
                    self.status = Status::Idle;
                }
                cx.emit(InertiaEvent::External(url.clone()));
            }
            Ok(VisitOutcome::Discarded) | Err(VisitError::Cancelled) => {}
            Err(error) => {
                tracing::warn!(%error, "inertia visit failed");
                if !is_async {
                    self.status = Status::Failed(error.to_string());
                }
                cx.emit(InertiaEvent::Failed(error.clone()));
            }
        }
        cx.notify();
    }
}

impl Render for InertiaApp {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().size_full();
        match (&self.mounted, &self.status) {
            (Some(mounted), _) => root.child(mounted.view.clone()),
            (None, Status::Failed(error)) => root.child(error.clone()),
            (None, _) => root,
        }
    }
}

/// A handle pages use to navigate. It holds a weak reference to the
/// [`InertiaApp`], so pages never keep it alive.
#[derive(Clone)]
pub struct Navigator {
    app: WeakEntity<InertiaApp>,
    client: Client,
}

impl Navigator {
    /// The client (to read the current page, the history, the cookies...).
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// The root view, if it still exists. Don't read or update it from
    /// [`super::InertiaPage::new`]: the app is mounting the page then.
    pub fn app(&self) -> Option<Entity<InertiaApp>> {
        self.app.upgrade()
    }

    /// A weak handle to the root view.
    pub fn weak_app(&self) -> WeakEntity<InertiaApp> {
        self.app.clone()
    }

    /// Navigate to a URL.
    pub fn visit(&self, url: &str, options: VisitOptions, window: &mut Window, cx: &mut App) {
        let url = url.to_owned();
        let _ = self
            .app
            .update(cx, |app, cx| app.visit(&url, options, window, cx));
    }

    /// Run a visit and get its outcome, typically a form submission:
    ///
    /// ```ignore
    /// let options = self.form.start(Method::Post);
    /// let submit = self.inertia.submit("/users", options, window, cx);
    /// cx.spawn(async move |this, cx| {
    ///     let result = submit.await;
    ///     this.update(cx, |this, cx| { this.form.finish(&result); cx.notify() }).ok();
    /// })
    /// .detach();
    /// ```
    pub fn submit(
        &self,
        url: &str,
        options: VisitOptions,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<VisitOutcome, VisitError>> {
        self.app
            .update(cx, |app, cx| {
                app.visit_with_result(url, options, window, cx)
            })
            .unwrap_or_else(|_| Task::ready(Err(VisitError::Cancelled)))
    }

    /// Prefetch a page in the background: a visit to it within the
    /// prefetch TTL is instant (hover, likely next step...).
    pub fn prefetch(&self, url: &str, cx: &mut App) {
        let prefetch = self.client.prefetch(url);
        cx.background_spawn(async move {
            if let Err(error) = prefetch.await {
                tracing::debug!(%error, "prefetch failed");
            }
        })
        .detach();
    }

    /// Load the next or previous page of an infinite scroll prop (see
    /// [`InertiaApp::load_scroll_page`]). Returns `false` when there's no
    /// such page.
    pub fn load_scroll_page(
        &self,
        prop: &str,
        intent: ScrollMergeIntent,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        self.app
            .update(cx, |app, cx| {
                app.load_scroll_page(prop, intent, window, cx)
                    .map(Task::detach)
                    .is_some()
            })
            .unwrap_or(false)
    }

    /// Reload the current page in the background.
    pub fn reload(
        &self,
        options: VisitOptions,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<VisitOutcome, VisitError>> {
        self.app
            .update(cx, |app, cx| app.reload(options, window, cx))
            .unwrap_or_else(|_| Task::ready(Err(VisitError::Cancelled)))
    }

    /// Go back. Deferred to the end of the current update, since it
    /// updates the page that is probably calling it.
    pub fn back(&self, window: &mut Window, cx: &mut App) {
        let app = self.app.clone();
        window.defer(cx, move |window, cx| {
            let _ = app.update(cx, |app, cx| app.back(window, cx));
        });
    }

    /// Go forward (deferred, like [`Navigator::back`]).
    pub fn forward(&self, window: &mut Window, cx: &mut App) {
        let app = self.app.clone();
        window.defer(cx, move |window, cx| {
            let _ = app.update(cx, |app, cx| app.forward(window, cx));
        });
    }
}
