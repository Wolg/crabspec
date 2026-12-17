//! Serves the secured example on `127.0.0.1:$PORT` (default 3000): the API, `/openapi.yaml` and
//! `/docs`. With `--features otel`, spans are also exported over OTLP/HTTP.

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    #[cfg(feature = "otel")]
    let provider = secured::observability::otel::init("secured")?;
    #[cfg(not(feature = "otel"))]
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();

    let port = std::env::var("PORT").unwrap_or_else(|_| "3000".into());
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await?;
    tracing::info!("listening on http://{}", listener.local_addr()?);
    axum::serve(listener, secured::server()).with_graceful_shutdown(async { tokio::signal::ctrl_c().await.ok(); }).await?;

    #[cfg(feature = "otel")]
    provider.shutdown()?;
    Ok(())
}
