//! Run the demo backend: `cargo run --ignore-rust-version` (listens on 127.0.0.1:8000,
//! or the address in `INERTIA_DEMO_ADDR`).

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let addr = std::env::var("INERTIA_DEMO_ADDR").unwrap_or_else(|_| "127.0.0.1:8000".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    println!("Inertia demo backend listening on http://{addr}");
    inertia_gpui_demo_backend::serve(listener).await
}
