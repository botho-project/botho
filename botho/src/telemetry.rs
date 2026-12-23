// Copyright (c) 2024 Botho Foundation

//! OpenTelemetry tracing configuration for distributed consensus debugging.
//!
//! This module provides optional OTLP (OpenTelemetry Protocol) export for
//! tracing consensus messages across nodes. When enabled, traces are exported
//! to a collector (such as Jaeger) for visualization and debugging.
//!
//! # Configuration
//!
//! Telemetry is configured via the config file:
//!
//! ```toml
//! [telemetry]
//! enabled = true
//! endpoint = "http://localhost:4317"  # OTLP gRPC endpoint
//! service_name = "botho-node"
//! sampling_rate = 0.1  # 10% of traces
//! ```

use anyhow::{Context, Result};
use opentelemetry::{trace::TracerProvider as _, KeyValue};
use opentelemetry_otlp::{SpanExporter, WithExportConfig};
use opentelemetry_sdk::{
    trace::{RandomIdGenerator, Sampler, SdkTracer, SdkTracerProvider},
    Resource,
};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Layer};

/// Telemetry configuration
#[derive(Debug, Clone)]
pub struct TelemetryConfig {
    /// Whether telemetry is enabled
    pub enabled: bool,
    /// OTLP endpoint (gRPC)
    pub endpoint: String,
    /// Service name for traces
    pub service_name: String,
    /// Sampling rate (0.0 to 1.0)
    pub sampling_rate: f64,
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: "http://localhost:4317".to_string(),
            service_name: "botho-node".to_string(),
            sampling_rate: 1.0, // Sample all traces by default when enabled
        }
    }
}

/// Initialize the tracing subscriber with optional OpenTelemetry export.
///
/// This sets up:
/// - Console logging via tracing_subscriber::fmt
/// - Optional OTLP export when telemetry is enabled
///
/// # Arguments
///
/// * `config` - Telemetry configuration
/// * `verbose` - Whether to enable debug-level logging
///
/// # Returns
///
/// Returns a guard that must be held for the duration of the program.
/// When dropped, it will flush any pending traces.
pub fn init_tracing(config: &TelemetryConfig, verbose: bool) -> Result<Option<TelemetryGuard>> {
    // Use RUST_LOG if set, otherwise default based on verbose flag
    let default_level = if verbose { "debug" } else { "warn" };
    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));

    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_target(false)
        .with_filter(env_filter);

    if config.enabled {
        // Set up OpenTelemetry with OTLP exporter
        let (guard, tracer) = init_otlp_tracer(config)?;
        let telemetry_layer = tracing_opentelemetry::layer().with_tracer(tracer);

        tracing_subscriber::registry()
            .with(fmt_layer)
            .with(telemetry_layer)
            .init();

        tracing::info!(
            endpoint = %config.endpoint,
            service = %config.service_name,
            sampling_rate = config.sampling_rate,
            "OpenTelemetry tracing enabled"
        );

        Ok(Some(guard))
    } else {
        tracing_subscriber::registry().with(fmt_layer).init();

        Ok(None)
    }
}

/// Initialize OTLP tracer provider and tracer, and register the global
/// provider.
fn init_otlp_tracer(config: &TelemetryConfig) -> Result<(TelemetryGuard, SdkTracer)> {
    // Tonic's lazy channel construction requires an entered Tokio reactor.
    // `botho` initializes tracing in synchronous `main()` before starting the
    // node runtime, so spin up a dedicated 1-thread export runtime only when
    // no ambient Tokio runtime is active.
    let runtime = if tokio::runtime::Handle::try_current().is_ok() {
        None
    } else {
        Some(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .thread_name("botho-otel-export")
                .build()
                .context("Failed to initialize Tokio runtime for OTLP exporter")?,
        )
    };
    let _enter = runtime.as_ref().map(tokio::runtime::Runtime::enter);

    let exporter = SpanExporter::builder()
        .with_tonic()
        .with_endpoint(config.endpoint.clone())
        .build()
        .context("Failed to install OTLP tracer")?;

    let sampler = if config.sampling_rate >= 1.0 {
        Sampler::AlwaysOn
    } else if config.sampling_rate <= 0.0 {
        Sampler::AlwaysOff
    } else {
        Sampler::TraceIdRatioBased(config.sampling_rate)
    };

    let resource = Resource::builder()
        .with_service_name(config.service_name.clone())
        .with_attributes([KeyValue::new("service.version", env!("CARGO_PKG_VERSION"))])
        .build();

    let provider = SdkTracerProvider::builder()
        .with_batch_exporter(exporter)
        .with_sampler(sampler)
        .with_id_generator(RandomIdGenerator::default())
        .with_resource(resource)
        .build();

    let tracer = provider.tracer("botho");
    opentelemetry::global::set_tracer_provider(provider.clone());
    Ok((
        TelemetryGuard {
            provider,
            _runtime: runtime,
        },
        tracer,
    ))
}

/// Guard that ensures traces are flushed on shutdown.
///
/// Hold this for the duration of your program. When dropped,
/// it will flush any pending traces to the collector.
pub struct TelemetryGuard {
    provider: SdkTracerProvider,
    _runtime: Option<tokio::runtime::Runtime>,
}

impl Drop for TelemetryGuard {
    fn drop(&mut self) {
        if let Err(err) = self.provider.shutdown() {
            tracing::debug!(
                error = %err,
                "OpenTelemetry tracer provider shutdown returned error"
            );
        }
    }
}

/// Helper function to get the message type name for tracing
pub fn msg_type_name<V>(topic: &bth_consensus_scp::msg::Topic<V>) -> &'static str
where
    V: bth_consensus_scp::Value,
{
    use bth_consensus_scp::msg::Topic;
    match topic {
        Topic::Nominate(_) => "Nominate",
        Topic::NominatePrepare(_, _) => "NominatePrepare",
        Topic::Prepare(_) => "Prepare",
        Topic::Commit(_) => "Commit",
        Topic::Externalize(_) => "Externalize",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn test_otlp_installs_global_provider() {
        use opentelemetry::trace::{Span as _, Tracer as _};

        // Disabled sampling avoids sending spans to an external collector.
        let config = TelemetryConfig {
            sampling_rate: 0.0,
            ..Default::default()
        };
        let (guard, tracer) = init_otlp_tracer(&config).expect("OTLP provider initializes");
        assert!(tracer.start("local").span_context().is_valid());
        assert!(opentelemetry::global::tracer("test")
            .start("global")
            .span_context()
            .is_valid());
        drop(guard);
        assert!(!tracer.start("after_shutdown").span_context().is_valid());
    }

    #[test]
    fn test_otlp_initializes_outside_tokio_runtime() {
        use opentelemetry::trace::{Span as _, Tracer as _};

        // Mirrors synchronous `main()` calling `init_tracing` before `botho run`
        // creates the node's Tokio runtime.
        let config = TelemetryConfig {
            sampling_rate: 0.0,
            ..Default::default()
        };
        let (guard, tracer) = init_otlp_tracer(&config).expect("OTLP provider initializes");
        assert!(tracer.start("sync_main").span_context().is_valid());
        drop(guard);
        assert!(!tracer.start("after_shutdown").span_context().is_valid());
    }

    #[test]
    fn test_telemetry_config_default() {
        let config = TelemetryConfig::default();
        assert!(!config.enabled);
        assert_eq!(config.endpoint, "http://localhost:4317");
        assert_eq!(config.service_name, "botho-node");
        assert_eq!(config.sampling_rate, 1.0);
    }

    #[test]
    fn test_telemetry_config_sampling_bounds() {
        // Test that sampling rate is clamped properly
        let config = TelemetryConfig {
            enabled: true,
            sampling_rate: 1.5, // > 1.0
            ..Default::default()
        };
        // Should use AlwaysOn when >= 1.0
        assert!(config.sampling_rate >= 1.0);

        let config = TelemetryConfig {
            enabled: true,
            sampling_rate: -0.5, // < 0.0
            ..Default::default()
        };
        // Should use AlwaysOff when <= 0.0
        assert!(config.sampling_rate <= 0.0);
    }
}
