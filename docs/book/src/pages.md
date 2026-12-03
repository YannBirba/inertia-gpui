# Pages and navigation

## The registry

`PageRegistry` maps component names to views. Names are only map keys: a server can never make the client
load code or a path.

```rust,ignore
let registry = PageRegistry::new()
    .register::<Home>("Home")
    .register::<UsersIndex>("Users/Index")
    .register::<UsersShow>("Users/Show");
```

A component without a view fails explicitly: the status becomes `Status::Failed` and
`InertiaEvent::UnknownComponent` is published. The previous page isn't kept half-mounted.

## Mount or update

When a page arrives:

- **another component** → a new view is created with `InertiaPage::new`, and background work tied to the
  old page (deferred loads, polling) is dropped;
- **the same component** (partial reload, validation errors, deferred props) → the existing view receives
  `InertiaPage::page_updated` and keeps its local state (scroll position, focus, text being typed).

## Navigating from a page

Pages get a `Navigator`. It holds a weak reference to the app, so pages never keep it alive:

```rust,ignore
self.inertia.visit("/users/1", VisitOptions::get(), window, cx);
self.inertia.reload(VisitOptions::get().only(["stats"]), window, cx).detach();
self.inertia.back(window, cx);
```

`VisitOptions` covers what the JavaScript router's options do:

| Builder | Effect |
|---|---|
| `get()`, `post(data)`, `put(data)`, `patch(data)`, `delete()` | Method and data (query string for `GET`, JSON body otherwise) |
| `only([...])`, `except([...])`, `reset([...])` | Partial reloads |
| `preserve_state()` | Keep the view even if the component changes |
| `replace()` | Replace the history entry instead of pushing one |
| `preserve_url()` | Keep the current URL |
| `background()` | Don't cancel the current navigation, don't show a loading state |
| `error_bag(name)` | Scope validation errors |
| `header(name, value)` | Extra request header |
| `file(key, part)`, `on_progress(f)` | Uploads |

## History

History lives in memory, or is kept between launches with `Client::persist_history` (see
[Security](security.md#history)). Back and forward restore the saved page **without a request**, like a browser
restoring from its cache. `Client::remember` and `Client::remembered` store local state with the
current entry (the native `useRemember`). A response with `clearHistory` empties it: after a logout, going
back can't show pages of the previous session.

## Events

`InertiaApp` publishes `InertiaEvent`s. Subscribe with `cx.subscribe(&app, ...)`:

| Event | When |
|---|---|
| `Navigated { component, url }` | A page was installed |
| `Flash(map)` | The response carried flash data: show a toast |
| `ValidationFailed(errors)` | A visit failed validation |
| `External(url)` | The server sent the user to another origin. Nothing is opened automatically: call `cx.open_url` if you want to |
| `Failed(error)` | A visit failed (network, HTTP error, invalid page...) |
| `UnknownComponent(name)` | No view for a component |
| `Realtime(event)` | Something happened on the [realtime connection](live-props.md) |

`InertiaApp::status()` tells whether a navigation is in flight (`Status::Loading`), to show a progress
indicator.
