# Forms and uploads

The backend validates. A failed submission redirects back, and the errors arrive in the `errors` prop of
the same page. `Form` carries them to the view, keeps the values, and tracks the submission.

## A form

```rust,ignore
use inertia_gpui::forms::Form;
use inertia_gpui::transport::Method;

struct UsersCreate {
    form: Form,
    inertia: Navigator,
}

impl UsersCreate {
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = self.form.start(Method::Post);              // processing = true
        let submit = self.inertia.submit("/users", options, window, cx);
        cx.spawn(async move |this, cx| {
            let result = submit.await;
            this.update(cx, |this, cx| {
                this.form.finish(&result);                        // errors, or success
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
```

`Form::new(json!({ "name": "", "email": "" }))` sets the initial values. Then:

| Method | |
|---|---|
| `set(field, value)`, `get(field)`, `text(field)`, `value::<T>(field)` | Values (dotted paths work) |
| `error(field)`, `errors()`, `has_errors()`, `clear_errors(..)`, `set_error(..)` | Validation errors |
| `processing()`, `progress()`, `was_successful()` | Submission state |
| `is_dirty()`, `reset()`, `reset_fields(&[..])`, `set_defaults()` | Defaults |
| `with_error_bag(name)` | Errors of one bag, for pages with several forms |
| `reset_on_success()` | Go back to the defaults after a successful submission |

On success the server usually redirects to another page, which `InertiaApp` mounts. On errors the same
component comes back: the view is kept, so is the text being typed, and `form.error("email")` returns
the message.

## Optimistic updates

To show the result of a mutation before the server answers, give the visit an optimistic update, like
the JavaScript client's `router.optimistic()`. It receives the current props and returns the props to
change:

```rust,ignore
let options = self
    .form
    .start(Method::Post)
    .optimistic(|props| {
        let mut todos = props["todos"].as_array().cloned().unwrap_or_default();
        todos.push(json!({ "title": "Write the docs", "done": false }));
        json!({ "todos": todos })
    });
self.inertia.submit("/todos", options, window, cx).detach();
```

The view's `page_updated` receives the updated page right away. When the visit ends, the update is
dropped:

| The visit... | The page shows |
|---|---|
| succeeds | the server's props |
| fails validation | the server's props, unchanged, with the errors |
| fails (HTTP or network error), is cancelled, or its task is dropped | the props from before the update |

The client keeps the server's page apart (`client.confirmed_page()`), and the history only records that
one. Several updates can be pending at once (background visits). If another page arrives in the
meantime, a poll or a live prop, the update runs again on its props, so it must only depend on its
input. An update applies to the page it was made on, not to the next one.

## CSRF

Nothing to do: on every mutation the client sends the `XSRF-TOKEN` cookie back in `X-XSRF-TOKEN`, like
Laravel expects, and only to the backend's origin.

## Uploads

```rust,ignore
use inertia_gpui::FilePart;

self.form.set_file("avatar", FilePart::read(path)?);
```

A form with files is sent as `multipart/form-data`, with the same key flattening as the JavaScript
client (`user[name]`, `photos[0]`). `form.progress()` follows the upload. Selecting files is plain GPUI:
`cx.prompt_for_paths(...)` opens the system dialog, and drag and drop works as usual.
