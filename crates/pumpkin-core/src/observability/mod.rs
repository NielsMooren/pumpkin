use std::net::SocketAddr;
use std::sync::{Arc, Weak};

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Meter, MeterProvider};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::metrics::SdkMeterProvider;
use prometheus::{Encoder, Registry, TextEncoder};
use pumpkin_config::ObservabilityConfig;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};

use crate::net::ClientPlatform;
use crate::server::Server;
use crate::world::World;

mod host;
mod metrics;
mod profiling;

pub use metrics::ServerMetrics;

/// Running observability state owned by the server.
pub struct Observability {
    pub(crate) address: SocketAddr,
    pub(crate) registry: Registry,
    provider: SdkMeterProvider,
    meter: Meter,
    profiler: Option<profiling::Profiler>,
}

impl Observability {
    pub(crate) fn register_server_gauges(&self, server: &Arc<Server>) {
        register_observable_gauges(server, &self.meter);
    }

    pub fn shutdown(&self) {
        if let Some(profiler) = &self.profiler {
            profiler.shutdown();
        }
        if let Err(err) = self.provider.shutdown() {
            debug!("Failed to shut down metrics provider: {err}");
        }
    }
}

/// Metrics state produced during server setup.
pub struct ObservabilitySetup {
    pub observability: Option<Observability>,
    pub metrics: Arc<ServerMetrics>,
}

/// Builds the Prometheus exporter and metric handles when enabled.
#[must_use]
pub fn setup(config: &ObservabilityConfig, instance_id: u64) -> ObservabilitySetup {
    if !config.enabled {
        return ObservabilitySetup {
            observability: None,
            metrics: Arc::new(ServerMetrics::noop()),
        };
    }

    match setup_enabled(config, instance_id) {
        Ok((observability, metrics)) => ObservabilitySetup {
            observability: Some(observability),
            metrics: Arc::new(metrics),
        },
        Err(err) => {
            warn!("Failed to initialize Prometheus metrics: {err}");
            ObservabilitySetup {
                observability: None,
                metrics: Arc::new(ServerMetrics::noop()),
            }
        }
    }
}

fn setup_enabled(
    config: &ObservabilityConfig,
    instance_id: u64,
) -> Result<(Observability, ServerMetrics), String> {
    let registry = Registry::new();
    let exporter = opentelemetry_prometheus::exporter()
        .with_registry(registry.clone())
        .build()
        .map_err(|err| err.to_string())?;
    let resource = Resource::builder()
        .with_service_name("pumpkin")
        .with_attribute(KeyValue::new("service.version", env!("CARGO_PKG_VERSION")))
        .with_attribute(KeyValue::new("vcs.revision", crate::GIT_HASH_FULL))
        .with_attribute(KeyValue::new(
            "service.instance.id",
            format!("{instance_id:016x}"),
        ))
        .build();
    let provider = SdkMeterProvider::builder()
        .with_resource(resource)
        .with_reader(exporter)
        .build();
    let meter = provider.meter("pumpkin");
    let metrics = ServerMetrics::new(&meter);
    host::register_host_gauges(&meter);
    let profiler = if config.pyroscope.enabled {
        profiling::Profiler::start(&config.pyroscope, instance_id)
    } else {
        None
    };
    Ok((
        Observability {
            address: config.address,
            registry,
            provider,
            meter,
            profiler,
        },
        metrics,
    ))
}

/// Maps a client platform to the `edition` metric attribute.
#[must_use]
pub(crate) const fn player_edition(client: &ClientPlatform) -> Option<&'static str> {
    match client {
        ClientPlatform::Java(_) => Some("java"),
        ClientPlatform::Bedrock(_) => Some("bedrock"),
        ClientPlatform::SimulatedPlayer(_) => None,
    }
}

/// Serves the Prometheus text exposition until the server stops.
pub async fn run_prometheus_server(
    address: SocketAddr,
    registry: Registry,
    stop_token: CancellationToken,
) {
    let listener = match TcpListener::bind(address).await {
        Ok(listener) => listener,
        Err(err) => {
            error!("Failed to bind Prometheus metrics endpoint on {address}: {err}");
            return;
        }
    };
    info!("Prometheus metrics endpoint is listening on http://{address}/metrics");
    let app = Router::new()
        .route("/metrics", get(metrics_handler))
        .with_state(registry);
    if let Err(err) = axum::serve(listener, app)
        .with_graceful_shutdown(stop_token.cancelled_owned())
        .await
    {
        error!("Prometheus metrics server error: {err}");
    }
}

async fn metrics_handler(State(registry): State<Registry>) -> Response {
    match tokio::task::spawn_blocking(move || encode_metrics(&registry)).await {
        Ok(Ok(body)) => Response::builder()
            .status(StatusCode::OK)
            .header(
                header::CONTENT_TYPE,
                "text/plain; version=0.0.4; charset=utf-8",
            )
            .body(Body::from(body))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
        Ok(Err(err)) => {
            error!("Failed to encode Prometheus metrics: {err}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to encode metrics",
            )
                .into_response()
        }
        Err(err) => {
            error!("Failed to join Prometheus metrics task: {err}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to encode metrics",
            )
                .into_response()
        }
    }
}

fn encode_metrics(registry: &Registry) -> Result<String, String> {
    let encoder = TextEncoder::new();
    let mut buffer = Vec::new();
    encoder
        .encode(&registry.gather(), &mut buffer)
        .map_err(|err| err.to_string())?;
    String::from_utf8(buffer).map_err(|err| err.to_string())
}

fn register_observable_gauges(server: &Arc<Server>, meter: &Meter) {
    register_build_info_gauge(meter);
    register_player_gauges(server, meter);
    register_server_gauges(server, meter);
    register_world_gauges(server, meter);
}

fn register_build_info_gauge(meter: &Meter) {
    let _ = meter
        .i64_observable_gauge("pumpkin.build.info")
        .with_description("Pumpkin build identity.")
        .with_callback(|observer| {
            observer.observe(
                1,
                &[
                    KeyValue::new("version", env!("CARGO_PKG_VERSION")),
                    KeyValue::new("git_hash", crate::GIT_HASH),
                    KeyValue::new("git_hash_full", crate::GIT_HASH_FULL),
                ],
            );
        })
        .build();
}

fn register_player_gauges(server: &Arc<Server>, meter: &Meter) {
    let weak = Arc::downgrade(server);
    let _ = meter
        .i64_observable_gauge("pumpkin.players.online")
        .with_unit("{player}")
        .with_description("Connected players by edition.")
        .with_callback(move |observer| {
            let Some(server) = weak.upgrade() else {
                return;
            };
            let mut java = 0i64;
            let mut bedrock = 0i64;
            server.for_each_player(|player| match player_edition(&player.client) {
                Some("java") => java += 1,
                Some("bedrock") => bedrock += 1,
                _ => {}
            });
            observer.observe(java, &[KeyValue::new("edition", "java")]);
            observer.observe(bedrock, &[KeyValue::new("edition", "bedrock")]);
        })
        .build();

    register_i64_server_gauge(
        server,
        meter,
        "pumpkin.network.pending_outgoing",
        "By",
        "Outgoing bytes waiting to be flushed across Java clients.",
        |server| {
            let mut total = 0usize;
            server.for_each_player(|player| {
                if let Some(java) = player.client.java() {
                    total = total.saturating_add(
                        java.pending_bytes
                            .load(std::sync::atomic::Ordering::Relaxed),
                    );
                }
            });
            i64::try_from(total).unwrap_or(i64::MAX)
        },
    );

    register_i64_server_gauge(
        server,
        meter,
        "pumpkin.players.max",
        "{player}",
        "Configured maximum player count.",
        |server| i64::from(server.max_players_across_editions()),
    );
}

fn register_server_gauges(server: &Arc<Server>, meter: &Meter) {
    register_i64_server_gauge(
        server,
        meter,
        "pumpkin.server.worlds",
        "{world}",
        "Loaded worlds.",
        |server| server.worlds.load().len() as i64,
    );
    register_i64_server_gauge(
        server,
        meter,
        "pumpkin.server.plugins",
        "{plugin}",
        "Active plugins.",
        |server| server.plugin_manager.active_plugin_count() as i64,
    );
    register_i64_server_gauge(
        server,
        meter,
        "pumpkin.server.scheduled_functions",
        "{scheduled_function}",
        "Datapack functions waiting in the schedule queue.",
        |server| server.scheduled_functions.queued_count() as i64,
    );
    register_i64_server_gauge(
        server,
        meter,
        "pumpkin.server.frozen",
        "1",
        "Whether the server tick is frozen (1) or running (0).",
        |server| i64::from(server.tick_rate_manager.is_frozen()),
    );
    register_i64_server_gauge(
        server,
        meter,
        "pumpkin.server.sprinting",
        "1",
        "Whether the server is in a tick sprint (1) or not (0).",
        |server| i64::from(server.tick_rate_manager.is_sprinting()),
    );
    register_f64_server_gauge(
        server,
        meter,
        "pumpkin.server.tickrate",
        "Hz",
        "Configured server tick rate.",
        |server| f64::from(server.tick_rate_manager.tickrate()),
    );
}

fn register_world_gauges(server: &Arc<Server>, meter: &Meter) {
    register_world_gauge(
        server,
        meter,
        "pumpkin.world.players",
        "{player}",
        "Connected players in each world.",
        |world| {
            world
                .players
                .load()
                .iter()
                .filter(|player| player_edition(&player.client).is_some())
                .count() as i64
        },
    );
    register_world_gauge(
        server,
        meter,
        "pumpkin.world.entities",
        "{entity}",
        "Loaded entities in each world.",
        |world| world.entities.load().len() as i64,
    );
    register_world_gauge(
        server,
        meter,
        "pumpkin.world.block_entities",
        "{block_entity}",
        "Loaded block entities in each world.",
        |world| {
            world
                .block_entities
                .iter()
                .map(|entry| entry.value().len())
                .sum::<usize>() as i64
        },
    );
    register_world_gauge(
        server,
        meter,
        "pumpkin.world.chunks.loaded",
        "{chunk}",
        "Loaded chunks in each world.",
        |world| world.level.loaded_chunk_count() as i64,
    );
    register_world_gauge(
        server,
        meter,
        "pumpkin.world.chunks.active",
        "{chunk}",
        "Chunks currently active in each world.",
        |world| {
            world
                .active_chunks
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len() as i64
        },
    );
    register_chunk_gauges(server, meter);
}

fn register_chunk_gauges(server: &Arc<Server>, meter: &Meter) {
    register_world_gauge(
        server,
        meter,
        "pumpkin.world.chunks.pending",
        "{chunk}",
        "Chunk positions tracked but not yet loaded.",
        |world| {
            let tracked = world
                .level
                .chunk_loading
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .tracked_count();
            i64::try_from(tracked.saturating_sub(world.level.loaded_chunk_count()))
                .unwrap_or(i64::MAX)
        },
    );
    register_world_gauge(
        server,
        meter,
        "pumpkin.world.chunks.high_priority",
        "{chunk}",
        "High priority chunk positions waiting for work.",
        |world| {
            let count = world
                .level
                .chunk_loading
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .high_priority_count();
            i64::try_from(count).unwrap_or(i64::MAX)
        },
    );
    register_world_gauge(
        server,
        meter,
        "pumpkin.world.chunks.tickets",
        "{ticket}",
        "Chunk loading tickets currently held.",
        |world| {
            let count = world
                .level
                .chunk_loading
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .ticket_count();
            i64::try_from(count).unwrap_or(i64::MAX)
        },
    );
    register_world_gauge(
        server,
        meter,
        "pumpkin.world.chunks.generating",
        "{task}",
        "Chunk generation stages currently running.",
        |world| i64::try_from(world.level.active_generation_count()).unwrap_or(i64::MAX),
    );
    register_world_gauge(
        server,
        meter,
        "pumpkin.world.chunks.pending_requests",
        "{request}",
        "Pending chunk load requests.",
        |world| i64::try_from(world.level.chunk_listener.pending_requests()).unwrap_or(i64::MAX),
    );
}

fn register_i64_server_gauge<F>(
    server: &Arc<Server>,
    meter: &Meter,
    name: &'static str,
    unit: &'static str,
    description: &'static str,
    value: F,
) where
    F: Fn(&Server) -> i64 + Send + Sync + 'static,
{
    let weak = Arc::downgrade(server);
    let _ = meter
        .i64_observable_gauge(name)
        .with_unit(unit)
        .with_description(description)
        .with_callback(move |observer| {
            if let Some(server) = weak.upgrade() {
                observer.observe(value(&server), &[]);
            }
        })
        .build();
}

fn register_f64_server_gauge<F>(
    server: &Arc<Server>,
    meter: &Meter,
    name: &'static str,
    unit: &'static str,
    description: &'static str,
    value: F,
) where
    F: Fn(&Server) -> f64 + Send + Sync + 'static,
{
    let weak = Arc::downgrade(server);
    let _ = meter
        .f64_observable_gauge(name)
        .with_unit(unit)
        .with_description(description)
        .with_callback(move |observer| {
            if let Some(server) = weak.upgrade() {
                observer.observe(value(&server), &[]);
            }
        })
        .build();
}

fn register_world_gauge<F>(
    server: &Arc<Server>,
    meter: &Meter,
    name: &'static str,
    unit: &'static str,
    description: &'static str,
    value: F,
) where
    F: Fn(&World) -> i64 + Send + Sync + 'static,
{
    let weak: Weak<Server> = Arc::downgrade(server);
    let _ = meter
        .i64_observable_gauge(name)
        .with_unit(unit)
        .with_description(description)
        .with_callback(move |observer| {
            let Some(server) = weak.upgrade() else {
                return;
            };
            let worlds = server.worlds.load();
            for world in worlds.iter() {
                observer.observe(
                    value(world),
                    &[KeyValue::new("world", world.dimension.minecraft_name)],
                );
            }
        })
        .build();
}
