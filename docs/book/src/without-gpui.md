# Using the client without GPUI

Without the `gpui` feature, you get the protocol client alone. Its futures don't borrow it and don't
need a particular runtime: await them on any executor.

```rust,ignore
use inertia_gpui::{Client, VisitOptions, VisitOutcome};

let client = Client::connect("http://127.0.0.1:8000")?;
if let VisitOutcome::Page(update) = client.visit("/users", VisitOptions::get()).await? {
    println!("{}: {:?}", update.page.component, update.page.props);
}
```

A `VisitOutcome` is a `Page` (with what changed: errors, flash, deferred groups to load, whether the
component changed), `External(url)`, or `Discarded` (a background response that arrived after the page
changed).

## Your own transport

`Client::new(config, transport)` takes anything implementing `Transport`: send one request, return one
response, never follow redirects, never handle cookies. The client does the rest, so every transport
behaves the same. That's also how the tests script the server.

## Live props without GPUI

```rust,ignore
use inertia_gpui::realtime::{Realtime, RealtimeConfig, TungsteniteConnector};

let config = RealtimeConfig::reverb("ws://127.0.0.1:8080", "app-key")?;
let (realtime, mut events, driver) = Realtime::new(config, client.clone(), TungsteniteConnector::new()?);
spawn(driver);                           // on any executor
realtime.follow(&page);                  // the page's live channels

let mut plan = LiveSubscriptions::for_page(&page);
while let Some(event) = events.next().await {
    if let RealtimeEvent::Broadcast(event) = event {
        if let Some(reload) = plan.on_event(&event.channel, &event.event, Instant::now()) {
            client.reload(reload).await?;
        }
    }
}
```
