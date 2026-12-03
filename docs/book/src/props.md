# Props

Props are the page's data, as the server sent them. Read them from the `Page`:

```rust,ignore
let users: Vec<User> = page.prop("users").and_then(Result::ok).unwrap_or_default();
let status = page.get("order.status");          // dotted paths, raw JSON
```

## Shared props

Props the server shares with every page (`auth`, `app`...) arrive merged into each page's props, like
any other.

## Partial reloads

Reload only some props, keeping the view:

```rust,ignore
inertia.reload(VisitOptions::get().only(["stats"]), window, cx).detach();
inertia.reload(VisitOptions::get().except(["users"]), window, cx).detach();
inertia.reload(VisitOptions::get().reset(["feed"]), window, cx).detach();
```

The received props are merged into the current ones with the official client's rules: `mergeProps`
append, `prependProps` prepend, `deepMergeProps` merge recursively, `matchPropsOn` updates items by key
instead of duplicating them. `reset` drops what was merged before.

## Deferred props

Props the server defers (`Inertia::defer`) aren't in the first response. `InertiaApp` loads them
right after the page is mounted, one request per group, and the view receives them in `page_updated`.
Until then, `prop_state` says they're pending:

```rust,ignore
use inertia_gpui::props::{PropState, prop_state};

match prop_state(&self.page, "stats") {
    PropState::Pending => div().child("Loading…"),
    PropState::Loaded => render_stats(&self.page.props["stats"]),
    PropState::Rescued => div().child("Couldn't load the stats"),
    PropState::Missing => div(),
}
```

## Once props

Props marked *once* are sent the first time and then remembered by the client: later visits announce
them in `X-Inertia-Except-Once-Props` and the server skips them, until they expire. Nothing to do in
the views.

## Infinite scroll

For a prop paginated with `Inertia::scroll`, load the next (or previous) page and merge it:

```rust,ignore
use inertia_gpui::navigation::ScrollMergeIntent;

// From a page view: the new items are merged and the view gets `page_updated`.
let loaded = self.inertia.load_scroll_page("posts", ScrollMergeIntent::Append, window, cx);
```

It returns `false` (`None` with `Client::load_scroll_page`) when there's no further page; the page's
`metadata.scroll_props` tells whether there's a next one, to hide the "Load more" button. The URL is kept. The list widget itself is up to your
application (GPUI's `uniform_list` works well).

## Prefetching

Fetch a page before the user asks for it; a visit within the TTL (`ClientConfig::prefetch_ttl`, 30 seconds
by default) uses it without a request:

```rust,ignore
self.inertia.prefetch("/users/1", cx);      // from a view, e.g. on hover
let prefetch = client.prefetch("/users/1"); // or the future, without GPUI
```

Any mutation (`POST`, `PUT`, `PATCH`, `DELETE`) flushes the prefetched pages, since it may have changed
them.

## Polling

Reload props periodically while a page is mounted:

```rust,ignore
use std::time::Duration;
use inertia_gpui::gpui::Poll;

// In InertiaPage::new — keep the task in the view; dropping it stops polling.
let poll = Poll::every(Duration::from_secs(10)).only(["stats"]).start(&inertia, window, cx);
```

Polling pauses while the window is inactive (the native counterpart of a background tab), unless
`.keep_alive()` is set, and stops when the page changes.

## Big integers

Servers that preserve big integers (`preserveBigIntegers`) send integers outside JavaScript's safe range
as `{"$bigint": "..."}` markers. Rust reads 64-bit integers exactly, so the client turns the markers in
the props and the flash data back into numbers when the page arrives:

```rust,ignore
let tracking: u64 = page.prop("order.tracking").unwrap()?; // 9007199254740993
```

Integers beyond 64 bits keep their marker; `protocol::big_integer` reads one as an `i128`, and reads plain
numbers too.
