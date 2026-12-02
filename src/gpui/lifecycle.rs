//! Page lifecycle helpers: polling.

use std::time::Duration;

use gpui::{App, Task, Window};

use super::adapter::Navigator;
use crate::navigation::VisitOptions;

/// How a page is polled.
#[derive(Debug, Clone)]
pub struct Poll {
    /// Time between two reloads.
    pub interval: Duration,
    /// The reload to run (usually a partial reload with `only`).
    pub options: VisitOptions,
    /// Keep polling while the window is inactive. By default polling pauses
    /// in inactive windows, the native counterpart of a background tab.
    pub keep_alive: bool,
}

impl Poll {
    /// Poll every `interval`, reloading every prop.
    pub fn every(interval: Duration) -> Self {
        Self {
            interval,
            options: VisitOptions::get(),
            keep_alive: false,
        }
    }

    /// Reload only these props.
    pub fn only(mut self, props: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.options = self.options.only(props);
        self
    }

    /// Keep polling while the window is inactive.
    pub fn keep_alive(mut self) -> Self {
        self.keep_alive = true;
        self
    }

    /// Start polling the current page. Polling stops when the returned task
    /// is dropped, when the component changes, or when the app is released.
    ///
    /// Safe to call from [`super::InertiaPage::new`]: it doesn't touch the
    /// [`super::InertiaApp`] entity, which is busy mounting the page.
    pub fn start(self, inertia: &Navigator, window: &mut Window, cx: &mut App) -> Task<()> {
        let app = inertia.weak_app();
        let component = inertia
            .client()
            .with_page(|page| page.map(|page| page.component.clone()));

        window.spawn(cx, async move |cx| {
            loop {
                cx.background_executor().timer(self.interval).await;

                let Ok(reload) = app.update_in(cx, |app, window, cx| {
                    if app.component().map(str::to_owned) != component {
                        return None;
                    }
                    if !self.keep_alive && !window.is_window_active() {
                        return Some(None);
                    }
                    Some(Some(app.reload(self.options.clone(), window, cx)))
                }) else {
                    return;
                };

                match reload {
                    None => return,
                    Some(None) => continue,
                    Some(Some(reload)) => {
                        let _ = reload.await;
                    }
                }
            }
        })
    }
}
