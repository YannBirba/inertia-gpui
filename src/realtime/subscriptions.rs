//! The subscription plan derived from `liveProps`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use indexmap::IndexMap;

use crate::navigation::VisitOptions;
use crate::protocol::{ChannelType, Page};

/// A channel to subscribe to, and the events to listen for on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscription {
    /// The channel name as the Pusher protocol expects it (`private-orders.1`).
    pub channel: String,
    /// The channel type (private and presence channels need authorization).
    pub kind: ChannelType,
    /// The event names.
    pub events: Vec<String>,
}

/// The live props of the current page.
#[derive(Debug, Clone, Default)]
pub struct LiveSubscriptions {
    /// `(channel, event)` → props it refreshes.
    routes: HashMap<(String, String), Vec<String>>,
    throttles: HashMap<String, Duration>,
    last_refresh: HashMap<String, Instant>,
    subscriptions: IndexMap<String, Subscription>,
}

impl LiveSubscriptions {
    /// Build the plan for a page.
    pub fn for_page(page: &Page) -> Self {
        let mut plan = Self::default();

        for (prop, state) in &page.metadata.live_props {
            if let Some(throttle) = state.throttle {
                plan.throttles
                    .insert(prop.clone(), Duration::from_millis(throttle));
            }
            for listener in &state.listeners {
                let channel = listener.channel.wire_name();
                let subscription = plan
                    .subscriptions
                    .entry(channel.clone())
                    .or_insert_with(|| Subscription {
                        channel: channel.clone(),
                        kind: listener.channel.kind,
                        events: Vec::new(),
                    });
                for event in &listener.events {
                    if !subscription.events.contains(event) {
                        subscription.events.push(event.clone());
                    }
                    let props = plan
                        .routes
                        .entry((channel.clone(), event.clone()))
                        .or_default();
                    if !props.contains(prop) {
                        props.push(prop.clone());
                    }
                }
            }
        }

        plan
    }

    /// The channels to subscribe to.
    pub fn subscriptions(&self) -> impl Iterator<Item = &Subscription> {
        self.subscriptions.values()
    }

    /// Whether the page has no live props.
    pub fn is_empty(&self) -> bool {
        self.subscriptions.is_empty()
    }

    /// The plan for a new version of the page (a partial reload, another
    /// page), keeping the throttling state of props that are still live.
    pub fn refresh(&mut self, page: &Page) {
        let mut next = Self::for_page(page);
        next.last_refresh = std::mem::take(&mut self.last_refresh)
            .into_iter()
            .filter(|(prop, _)| page.metadata.live_props.contains_key(prop))
            .collect();
        *self = next;
    }

    /// Handle a broadcast event: returns the partial reload to run, if any
    /// prop listens for it and isn't throttled.
    ///
    /// Laravel broadcasts events under their class name
    /// (`App\Events\OrderUpdated`) unless they define `broadcastAs`; a
    /// listener for `OrderUpdated` matches both.
    pub fn on_event(&mut self, channel: &str, event: &str, now: Instant) -> Option<VisitOptions> {
        let short = event.rsplit(['\\', '.']).next().unwrap_or(event);
        let props: Vec<String> = self
            .routes
            .get(&(channel.to_owned(), event.to_owned()))
            .or_else(|| self.routes.get(&(channel.to_owned(), short.to_owned())))?
            .iter()
            .filter(|prop| {
                let throttle = self.throttles.get(*prop).copied().unwrap_or_default();
                self.last_refresh
                    .get(*prop)
                    .is_none_or(|last| now.duration_since(*last) >= throttle)
            })
            .cloned()
            .collect();

        if props.is_empty() {
            return None;
        }
        for prop in &props {
            self.last_refresh.insert(prop.clone(), now);
        }

        Some(
            VisitOptions::get()
                .only(props)
                .background()
                .preserve_state(),
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn page() -> Page {
        serde_json::from_value(json!({
            "component": "Orders/Show", "url": "/orders/1", "version": "1", "props": {},
            "liveProps": {
                "order": {
                    "listeners": [{ "channel": { "name": "orders.1", "type": "private" }, "events": ["OrderUpdated"] }],
                    "throttle": 1000,
                },
                "stats": {
                    "listeners": [{ "channel": { "name": "orders.1", "type": "private" }, "events": ["OrderUpdated", "OrderShipped"] }],
                },
            },
        }))
        .unwrap()
    }

    #[test]
    fn groups_listeners_by_channel() {
        let plan = LiveSubscriptions::for_page(&page());
        let subscriptions: Vec<_> = plan.subscriptions().collect();

        assert_eq!(subscriptions.len(), 1);
        assert_eq!(subscriptions[0].channel, "private-orders.1");
        assert_eq!(subscriptions[0].events, ["OrderUpdated", "OrderShipped"]);
    }

    #[test]
    fn events_trigger_throttled_partial_reloads() {
        let mut plan = LiveSubscriptions::for_page(&page());
        let start = Instant::now();

        let visit = plan
            .on_event("private-orders.1", "OrderUpdated", start)
            .unwrap();
        assert_eq!(visit.only, ["order", "stats"]);
        assert!(visit.is_async);

        let visit = plan
            .on_event(
                "private-orders.1",
                "OrderUpdated",
                start + Duration::from_millis(10),
            )
            .unwrap();
        assert_eq!(visit.only, ["stats"]);

        assert!(
            plan.on_event("private-orders.1", "Unknown", start)
                .is_none()
        );
    }

    #[test]
    fn matches_laravel_class_names_and_keeps_throttles() {
        let mut plan = LiveSubscriptions::for_page(&page());
        let start = Instant::now();

        let visit = plan
            .on_event("private-orders.1", "App\\Events\\OrderUpdated", start)
            .unwrap();
        assert_eq!(visit.only, ["order", "stats"]);

        plan.refresh(&page());
        let visit = plan
            .on_event(
                "private-orders.1",
                "OrderUpdated",
                start + Duration::from_millis(10),
            )
            .unwrap();
        assert_eq!(visit.only, ["stats"]);
    }
}
