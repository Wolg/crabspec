mod api;
mod handlers;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The Laravel app's database and JWT secret: `DATABASE_URL=postgres://... JWT_SECRET=...`.
    let app = handlers::App::from_env().await?;
    let addr = std::env::var("ADDR").unwrap_or_else(|_| "127.0.0.1:8001".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    eprintln!("listening on http://{addr}");
    axum::serve(listener, handlers::router(app)).await?;
    Ok(())
}
