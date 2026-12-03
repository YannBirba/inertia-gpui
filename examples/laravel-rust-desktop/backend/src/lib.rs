//! A demo Inertia backend: `inertia-laravel-rust` on Axum, exposing the
//! scenarios of RFC-001 §14.2. It is the reference server for the desktop
//! example and for the contract tests of `inertia-gpui`.
//!
//! | Route | Scenario |
//! |---|---|
//! | `GET /` | First page |
//! | `GET /users` | List |
//! | `GET /users/create` | Form |
//! | `POST /users` | Create (validated) |
//! | `GET /users/{id}` | Show |
//! | `PATCH /users/{id}` | Update (validated) |
//! | `DELETE /users/{id}` | Delete |
//! | `GET /dashboard` | Deferred and once props |
//! | `GET /feed` | Infinite scroll |
//! | `GET /profile` | Shared props |
//! | `GET /live` | Live props |
//! | `POST /orders/1/ship` | Updates the order, broadcasts `OrderUpdated` |
//! | `GET /app/{key}` | Pusher-protocol WebSocket (a stand-in for Reverb) |
//! | `POST /broadcasting/auth` | Private/presence channel authorization |
//! | `GET/POST /login`, `POST /logout` | Session, `clearHistory` |
//! | `POST /documents` | Multipart uploads |
//! | `GET /away` | External location |
//!
//! The CSRF middleware is a stand-in that mimics Laravel's `VerifyCsrfToken`
//! (an `XSRF-TOKEN` cookie, checked against `X-XSRF-TOKEN` on mutations),
//! since `inertia-laravel-rust` doesn't ship one. Likewise, [`broadcast`] is
//! a small Pusher-compatible server standing in for Laravel Reverb.

pub mod broadcast;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::{FromRef, Multipart, Path, Query, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use inertia::axum::InertiaLayer;
use inertia::{
    Config, Inertia, LiveChannel, LiveListener, ProvidesScrollMetadata, ScrollMetadata,
    ValidationErrors, props,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tower_sessions::cookie::time::Duration;
use tower_sessions::{Expiry, MemoryStore, Session, SessionManagerLayer};

pub use broadcast::{APP_KEY, Broadcaster};

/// The asset version the backend announces.
pub const VERSION: &str = "demo-1";

/// A user.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    /// The id.
    pub id: u64,
    /// The name.
    pub name: String,
    /// The email.
    pub email: String,
}

#[derive(Debug, Deserialize)]
struct UserInput {
    #[serde(default)]
    name: String,
    #[serde(default)]
    email: String,
}

#[derive(Debug, Deserialize)]
struct LoginInput {
    #[serde(default)]
    email: String,
}

#[derive(Clone)]
struct AppState {
    users: Arc<Mutex<Vec<User>>>,
    next_id: Arc<AtomicU64>,
    order_status: Arc<Mutex<String>>,
    broadcaster: Broadcaster,
}

impl FromRef<AppState> for Broadcaster {
    fn from_ref(state: &AppState) -> Self {
        state.broadcaster.clone()
    }
}

/// The demo application.
pub fn app() -> Router {
    app_with(Broadcaster::default())
}

/// The demo application, broadcasting through `broadcaster` (to trigger
/// events from tests).
pub fn app_with(broadcaster: Broadcaster) -> Router {
    let state = AppState {
        users: Arc::default(),
        next_id: Arc::default(),
        order_status: Arc::new(Mutex::new("pending".into())),
        broadcaster,
    };
    {
        let mut users = state.users.lock().unwrap();
        users.push(User {
            id: 1,
            name: "Ada Lovelace".into(),
            email: "ada@example.test".into(),
        });
        users.push(User {
            id: 2,
            name: "Alan Turing".into(),
            email: "alan@example.test".into(),
        });
        state.next_id.store(3, Ordering::SeqCst);
    }

    Router::new()
        .route("/", get(home))
        .route("/users", get(users_index).post(users_store))
        .route("/users/create", get(users_create))
        .route(
            "/users/{id}",
            get(users_show).patch(users_update).delete(users_destroy),
        )
        .route("/dashboard", get(dashboard))
        .route("/feed", get(feed))
        .route("/profile", get(profile))
        .route("/live", get(live))
        .route("/orders/1/ship", post(ship_order))
        .route("/broadcasting/auth", post(broadcast::authorize))
        .route("/app/{key}", get(broadcast::socket))
        .route("/login", get(login_form).post(login))
        .route("/logout", post(logout))
        .route("/documents", get(documents).post(upload))
        .route("/away", get(away))
        .route_layer(middleware::from_fn(share_auth))
        .with_state(state)
        .layer(InertiaLayer::new(Config::new().version(VERSION)))
        .layer(middleware::from_fn(csrf))
        .layer(
            SessionManagerLayer::new(MemoryStore::default())
                .with_secure(false)
                // Laravel's default `SESSION_LIFETIME`: a cookie that
                // outlives the window, kept by clients that persist cookies.
                .with_expiry(Expiry::OnInactivity(Duration::minutes(120))),
        )
}

/// Serve the demo application.
pub async fn serve(listener: tokio::net::TcpListener) -> std::io::Result<()> {
    serve_with(listener, Broadcaster::default()).await
}

/// Serve the demo application, broadcasting through `broadcaster`.
pub async fn serve_with(
    listener: tokio::net::TcpListener,
    broadcaster: Broadcaster,
) -> std::io::Result<()> {
    axum::serve(listener, app_with(broadcaster)).await
}

async fn share_auth(inertia: Inertia, session: Session, request: Request, next: Next) -> Response {
    let user: Option<String> = session.get("user").await.ok().flatten();
    inertia.share("auth", json!({ "user": user }));
    inertia.share("app", json!({ "name": "Inertia GPUI demo" }));
    next.run(request).await
}

/// Laravel-style CSRF protection: the token lives in the session, is sent
/// to the client in the `XSRF-TOKEN` cookie and must come back in the
/// `X-XSRF-TOKEN` header of every mutation.
async fn csrf(session: Session, request: Request, next: Next) -> Response {
    static COUNTER: AtomicU64 = AtomicU64::new(1);

    let token = match session.get::<String>("_token").await.ok().flatten() {
        Some(token) => token,
        None => {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default();
            let token = format!("{nanos:x}{:x}", COUNTER.fetch_add(1, Ordering::Relaxed));
            let _ = session.insert("_token", token.clone()).await;
            token
        }
    };

    if request.method() != Method::GET && request.method() != Method::HEAD {
        let sent = request
            .headers()
            .get("x-xsrf-token")
            .and_then(|value| value.to_str().ok());
        if sent != Some(token.as_str()) {
            return (StatusCode::from_u16(419).unwrap(), "CSRF token mismatch.").into_response();
        }
    }

    let mut response = next.run(request).await;
    if let Ok(cookie) = HeaderValue::from_str(&format!("XSRF-TOKEN={token}; Path=/; SameSite=Lax"))
    {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    response
}

async fn home(inertia: Inertia) -> inertia::Response {
    inertia.render("Home", props! { "greeting" => "Hello from Rust" })
}

async fn users_index(inertia: Inertia, State(state): State<AppState>) -> inertia::Response {
    let users = state.users.lock().unwrap().clone();
    inertia.render("Users/Index", props! { "users" => users })
}

async fn users_create(inertia: Inertia) -> inertia::Response {
    inertia.render("Users/Create", ())
}

fn validate(input: &UserInput) -> ValidationErrors {
    let mut errors = ValidationErrors::new();
    if input.name.trim().is_empty() {
        errors.add("name", "The name field is required.");
    }
    if !input.email.contains('@') {
        errors.add("email", "The email field must be a valid email address.");
    }
    errors
}

async fn users_store(
    inertia: Inertia,
    State(state): State<AppState>,
    Json(input): Json<UserInput>,
) -> Response {
    let errors = validate(&input);
    if !errors.is_empty() {
        return inertia.back_with_errors(errors).into_response();
    }

    let id = state.next_id.fetch_add(1, Ordering::SeqCst);
    state.users.lock().unwrap().push(User {
        id,
        name: input.name,
        email: input.email,
    });
    inertia.flash("message", "User created.");
    inertia::redirect(&format!("/users/{id}")).into_response()
}

async fn users_show(
    inertia: Inertia,
    State(state): State<AppState>,
    Path(id): Path<u64>,
) -> Response {
    let user = state
        .users
        .lock()
        .unwrap()
        .iter()
        .find(|user| user.id == id)
        .cloned();
    match user {
        Some(user) => inertia
            .render("Users/Show", props! { "user" => user })
            .into_response(),
        None => (
            StatusCode::NOT_FOUND,
            inertia.render("Errors/NotFound", props! { "status" => 404 }),
        )
            .into_response(),
    }
}

async fn users_update(
    inertia: Inertia,
    State(state): State<AppState>,
    Path(id): Path<u64>,
    Json(input): Json<UserInput>,
) -> Response {
    let errors = validate(&input);
    if !errors.is_empty() {
        return inertia.back_with_errors(errors).into_response();
    }

    let mut users = state.users.lock().unwrap();
    let Some(user) = users.iter_mut().find(|user| user.id == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    user.name = input.name;
    user.email = input.email;
    inertia.flash("message", "User updated.");
    inertia::redirect(&format!("/users/{id}")).into_response()
}

async fn users_destroy(
    inertia: Inertia,
    State(state): State<AppState>,
    Path(id): Path<u64>,
) -> Response {
    state.users.lock().unwrap().retain(|user| user.id != id);
    inertia.flash("message", "User deleted.");
    inertia::redirect("/users").into_response()
}

async fn dashboard(inertia: Inertia, State(state): State<AppState>) -> inertia::Response {
    let count = state.users.lock().unwrap().len();
    inertia.render(
        "Dashboard",
        props! {
            "title" => "Dashboard",
            "stats" => inertia::defer(move || async move { json!({ "users": count }) }),
            // Sent once, then remembered by the client and skipped by the server.
            "plans" => inertia::once(async || ["Hobby", "Pro", "Team"]),
        },
    )
}

/// The posts of the feed: 5 pages of 10.
pub const FEED_PAGES: u64 = 5;

#[derive(Serialize)]
struct FeedPage {
    data: Vec<serde_json::Value>,
    #[serde(skip)]
    page: u64,
}

impl ProvidesScrollMetadata for FeedPage {
    fn scroll_metadata(&self) -> ScrollMetadata {
        ScrollMetadata::pages("page", self.page, FEED_PAGES)
    }
}

#[derive(Deserialize)]
struct FeedQuery {
    page: Option<u64>,
}

async fn feed(inertia: Inertia, Query(query): Query<FeedQuery>) -> inertia::Response {
    let page = query.page.unwrap_or(1).clamp(1, FEED_PAGES);
    let data = (1..=10)
        .map(|n| {
            let id = (page - 1) * 10 + n;
            json!({ "id": id, "title": format!("Post #{id}") })
        })
        .collect();
    inertia.render(
        "Feed",
        props! { "posts" => inertia::scroll(FeedPage { data, page }) },
    )
}

async fn profile(inertia: Inertia) -> inertia::Response {
    inertia.render("Profile", ())
}

async fn live(inertia: Inertia, State(state): State<AppState>) -> inertia::Response {
    let status = state.order_status.lock().unwrap().clone();
    inertia
        .render(
            "Live",
            props! {
                "order" => inertia::live(
                    json!({ "id": 1, "status": status, "tracking": TRACKING_NUMBER }),
                    [LiveListener::new(LiveChannel::private("orders.1"), ["OrderUpdated"])],
                ),
            },
        )
        // The tracking number is past JavaScript's safe integers.
        .preserve_big_integers(true)
}

/// The order's tracking number: larger than JavaScript's
/// `Number.MAX_SAFE_INTEGER`, so it travels as a `{"$bigint": ...}` marker.
pub const TRACKING_NUMBER: u64 = 9_007_199_254_740_993;

/// Ship the order and tell every listener, like a Laravel event
/// implementing `ShouldBroadcast` would.
async fn ship_order(inertia: Inertia, State(state): State<AppState>) -> Response {
    let status = {
        let mut status = state.order_status.lock().unwrap();
        *status = if *status == "pending" {
            "shipped"
        } else {
            "delivered"
        }
        .into();
        status.clone()
    };
    state.broadcaster.broadcast(
        "private-orders.1",
        "App\\Events\\OrderUpdated",
        json!({ "id": 1, "status": status }),
    );
    inertia.back().into_response()
}

async fn login_form(inertia: Inertia) -> inertia::Response {
    inertia.render("Auth/Login", ())
}

async fn login(inertia: Inertia, session: Session, Json(input): Json<LoginInput>) -> Response {
    if !input.email.contains('@') {
        return inertia
            .back_with_errors(
                ValidationErrors::new()
                    .with("email", "These credentials do not match our records."),
            )
            .into_response();
    }
    let _ = session.cycle_id().await;
    let _ = session.insert("user", input.email).await;
    inertia::redirect("/dashboard").into_response()
}

async fn logout(inertia: Inertia, session: Session) -> Response {
    let _ = session.remove::<String>("user").await;
    let _ = session.cycle_id().await;
    inertia.clear_history();
    inertia::redirect("/login").into_response()
}

async fn documents(inertia: Inertia) -> inertia::Response {
    inertia.render("Documents", ())
}

async fn upload(inertia: Inertia, mut multipart: Multipart) -> Response {
    let mut received = Vec::new();
    while let Ok(Some(field)) = multipart.next_field().await {
        let name = field.name().unwrap_or_default().to_owned();
        let file_name = field.file_name().map(str::to_owned);
        let size = field
            .bytes()
            .await
            .map(|bytes| bytes.len())
            .unwrap_or_default();
        received.push(json!({ "field": name, "file": file_name, "size": size }));
    }
    inertia.flash("uploaded", received);
    inertia.back().into_response()
}

async fn away(inertia: Inertia) -> Response {
    inertia.location("https://inertiajs.com").into_response()
}
