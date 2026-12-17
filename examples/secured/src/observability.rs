//! Recipe: trace every request with tower-http's `TraceLayer`, naming the spec's operation.
//! See [docs/recipes.md](../../../docs/recipes.md#tracing-requests-with-the-operation-id).
//!
//! The span has a fixed name (`request`) and records the operation id as a field. The span is
//! made before the handler runs, and the generated handler is what inserts `rt::OperationInfo`
//! into the request, so the operation is looked up from the route instead:
//! `Operation::from_route(method, MatchedPath)` (see docs/observability.md).
//!
//! `TraceLayer` only creates `tracing` spans. Sending them to an OpenTelemetry collector takes a
//! subscriber layer and an exporter: [`otel::init`], behind the `otel` cargo feature.

use axum::extract::MatchedPath;
use axum::http::Request;
use tower_http::classify::{ServerErrorsAsFailures, SharedClassifier};
use tower_http::trace::{DefaultOnResponse, TraceLayer};
use tracing::{Level, Span};

use crate::api::server::Operation;

/// Makes each request's span: `request{http.request.method, http.route, operation}`.
#[derive(Debug, Clone, Copy, Default)]
pub struct OperationSpan;

impl<B> tower_http::trace::MakeSpan<B> for OperationSpan {
    fn make_span(&mut self, request: &Request<B>) -> Span {
        // `MatchedPath` is set: `Router::layer` wraps each route after routing. It is the spec's
        // template (`/pets/{petId}`), never the raw URI, so it is safe as a metric label too.
        let route = request.extensions().get::<MatchedPath>().map(MatchedPath::as_str);
        let operation = route.and_then(|route| Operation::from_route(request.method(), route)).map(|op| op.info().id);
        tracing::info_span!(
            "request",
            http.request.method = %request.method(),
            http.route = route,
            operation = operation,
        )
    }
}

/// The layer type, for code that stores it.
pub type OperationTraceLayer = TraceLayer<SharedClassifier<ServerErrorsAsFailures>, OperationSpan, tower_http::trace::DefaultOnRequest, DefaultOnResponse>;

/// `app.layer(trace_layer())`. The URI and headers are not recorded: they may carry
/// credentials (a query API key, `Authorization`).
pub fn trace_layer() -> OperationTraceLayer {
    TraceLayer::new_for_http().make_span_with(OperationSpan).on_response(DefaultOnResponse::new().level(Level::INFO))
}

/// Exporting the spans to an OpenTelemetry collector over OTLP/HTTP. Enable with
/// `--features otel`.
#[cfg(feature = "otel")]
pub mod otel {
    use opentelemetry::trace::TracerProvider as _;
    use opentelemetry_otlp::SpanExporter;
    use opentelemetry_sdk::Resource;
    use opentelemetry_sdk::trace::SdkTracerProvider;
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    use tracing_subscriber::{EnvFilter, fmt};

    /// Installs a subscriber that logs to stdout and exports spans over OTLP/HTTP. The endpoint
    /// comes from `OTEL_EXPORTER_OTLP_ENDPOINT` (default `http://localhost:4318`).
    ///
    /// Keep the returned provider and call `shutdown()` on it before exiting, or the last
    /// batch of spans is lost.
    pub fn init(service_name: &'static str) -> Result<SdkTracerProvider, Box<dyn std::error::Error + Send + Sync>> {
        let exporter = SpanExporter::builder().with_http().build()?;
        let provider = SdkTracerProvider::builder()
            .with_batch_exporter(exporter)
            .with_resource(Resource::builder().with_service_name(service_name).build())
            .build();
        tracing_subscriber::registry()
            .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
            .with(fmt::layer())
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer(service_name)))
            .try_init()?;
        Ok(provider)
    }
}
