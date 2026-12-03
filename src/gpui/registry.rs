//! The page registry: component names sent by the server → compiled GPUI views.
//!
//! The server only sends a name (`Users/Index`). It is looked up in a map
//! filled at startup; it is never interpreted as a path or as code.

use std::collections::HashMap;

use gpui::{AnyView, App, AppContext, Context, Entity, Render, Window};

use super::adapter::Navigator;
use crate::protocol::Page;

/// A GPUI view that renders an Inertia page.
///
/// The view owns its local state (inputs, scroll, selection...). The page
/// object is only its input: [`InertiaPage::new`] receives the first one,
/// [`InertiaPage::page_updated`] the merged result of later visits to the
/// same component (partial reloads, deferred props, form errors...).
pub trait InertiaPage: Render + Sized + 'static {
    /// Build the view for a page.
    fn new(page: &Page, inertia: Navigator, window: &mut Window, cx: &mut Context<Self>) -> Self;

    /// The page changed but the component stayed the same. The default
    /// implementation only re-renders; override it to refresh derived state.
    fn page_updated(&mut self, page: &Page, window: &mut Window, cx: &mut Context<Self>) {
        let _ = (page, window);
        cx.notify();
    }
}

type Factory = Box<dyn Fn(&Page, Navigator, &mut Window, &mut App) -> MountedPage>;
type Updater = Box<dyn Fn(&Page, &mut Window, &mut App)>;

/// The view of the current page, type-erased.
pub struct MountedPage {
    /// The component it renders.
    pub component: String,
    /// The view.
    pub view: AnyView,
    update: Updater,
}

impl MountedPage {
    /// Mount an existing entity (for pages built outside the registry).
    pub fn new<P: InertiaPage>(component: impl Into<String>, entity: Entity<P>) -> Self {
        let handle = entity.clone();
        Self {
            component: component.into(),
            view: entity.into(),
            update: Box::new(move |page, window, cx| {
                handle.update(cx, |view, cx| view.page_updated(page, window, cx));
            }),
        }
    }

    /// Hand an updated page to the view.
    pub fn update(&self, page: &Page, window: &mut Window, cx: &mut App) {
        (self.update)(page, window, cx);
    }
}

/// Why a page couldn't be mounted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RegistryError {
    /// The server sent a component no view is registered for.
    #[error("no GPUI view is registered for the Inertia component `{0}`")]
    UnknownComponent(String),
}

/// Component name → view factory.
#[derive(Default)]
pub struct PageRegistry {
    factories: HashMap<String, Factory>,
}

impl PageRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a view for a component name.
    pub fn register<P: InertiaPage>(mut self, component: impl Into<String>) -> Self {
        self.insert::<P>(component);
        self
    }

    /// Register a view for a component name.
    pub fn insert<P: InertiaPage>(&mut self, component: impl Into<String>) {
        let component = component.into();
        let name = component.clone();
        self.factories.insert(
            component,
            Box::new(move |page, inertia, window, cx| {
                let entity = cx.new(|cx| P::new(page, inertia, window, cx));
                MountedPage::new(name.clone(), entity)
            }),
        );
    }

    /// Whether a component is registered.
    pub fn contains(&self, component: &str) -> bool {
        self.factories.contains_key(component)
    }

    /// The registered component names.
    pub fn components(&self) -> impl Iterator<Item = &str> {
        self.factories.keys().map(String::as_str)
    }

    /// Build the view for a page.
    pub fn mount(
        &self,
        page: &Page,
        inertia: Navigator,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<MountedPage, RegistryError> {
        let factory = self
            .factories
            .get(&page.component)
            .ok_or_else(|| RegistryError::UnknownComponent(page.component.clone()))?;
        Ok(factory(page, inertia, window, cx))
    }
}
