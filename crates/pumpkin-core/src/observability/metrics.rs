use std::time::Duration;

use opentelemetry::KeyValue;
use opentelemetry::metrics::noop::NoopMeterProvider;
use opentelemetry::metrics::{Counter, Histogram, Meter, MeterProvider};

const TICK_DURATION_BUCKETS: &[f64] = &[
    0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 20.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0,
];
const TICK_BEHIND_BUCKETS: &[f64] = &[
    100.0, 250.0, 500.0, 1000.0, 2000.0, 3000.0, 5000.0, 10_000.0, 30_000.0,
];
const PING_BUCKETS: &[f64] = &[
    1.0, 5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2000.0,
];
const CONNECTION_DURATION_BUCKETS: &[f64] = &[
    10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0, 10_000.0, 30_000.0, 60_000.0,
];
const CHUNK_GENERATION_BUCKETS: &[f64] = &[
    0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0,
    10_000.0,
];
const CHUNK_SEND_BUCKETS: &[f64] = &[
    1.0, 5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0, 10_000.0,
];
const EVENT_DURATION_BUCKETS: &[f64] = &[
    0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0,
];

struct TickMetrics {
    ticks: Counter<u64>,
    tick_duration: Histogram<f64>,
    tick_over_budget: Counter<u64>,
    ticks_skipped: Counter<u64>,
    tick_behind: Histogram<f64>,
    server_tick_phase: Histogram<f64>,
}

impl TickMetrics {
    fn new(meter: &Meter) -> Self {
        Self {
            ticks: meter
                .u64_counter("pumpkin.server.ticks")
                .with_unit("{tick}")
                .with_description("Server ticks processed.")
                .build(),
            tick_duration: meter
                .f64_histogram("pumpkin.server.tick.duration")
                .with_unit("ms")
                .with_description("Wall-clock duration of each server tick.")
                .with_boundaries(TICK_DURATION_BUCKETS.to_vec())
                .build(),
            tick_over_budget: meter
                .u64_counter("pumpkin.server.tick.over_budget")
                .with_unit("{tick}")
                .with_description("Ticks whose work exceeded the configured tick budget.")
                .build(),
            ticks_skipped: meter
                .u64_counter("pumpkin.server.ticks.skipped")
                .with_unit("{tick}")
                .with_description("Ticks skipped by the overload catch-up skip.")
                .build(),
            tick_behind: meter
                .f64_histogram("pumpkin.server.tick.behind")
                .with_unit("ms")
                .with_description(
                    "How far behind schedule the tick loop was when it skipped ticks.",
                )
                .with_boundaries(TICK_BEHIND_BUCKETS.to_vec())
                .build(),
            server_tick_phase: meter
                .f64_histogram("pumpkin.server.tick.phase.duration")
                .with_unit("ms")
                .with_description("Duration of each phase of a server tick.")
                .with_boundaries(TICK_DURATION_BUCKETS.to_vec())
                .build(),
        }
    }
}

struct WorldMetrics {
    world_tick_duration: Histogram<f64>,
    world_tick_phase: Histogram<f64>,
    chunk_generation: Histogram<f64>,
    chunk_load: Histogram<f64>,
    chunk_load_missing: Counter<u64>,
    chunk_save: Histogram<f64>,
    chunk_save_request: Histogram<f64>,
    chunks_saved: Counter<u64>,
}

impl WorldMetrics {
    fn new(meter: &Meter) -> Self {
        Self {
            world_tick_duration: meter
                .f64_histogram("pumpkin.world.tick.duration")
                .with_unit("ms")
                .with_description("Duration of each world tick.")
                .with_boundaries(TICK_DURATION_BUCKETS.to_vec())
                .build(),
            world_tick_phase: meter
                .f64_histogram("pumpkin.world.tick.phase.duration")
                .with_unit("ms")
                .with_description("Duration of each phase of a world tick.")
                .with_boundaries(TICK_DURATION_BUCKETS.to_vec())
                .build(),
            chunk_generation: meter
                .f64_histogram("pumpkin.world.chunk.generation.duration")
                .with_unit("ms")
                .with_description("Duration of each chunk generation stage.")
                .with_boundaries(CHUNK_GENERATION_BUCKETS.to_vec())
                .build(),
            chunk_load: meter
                .f64_histogram("pumpkin.world.chunk.load.duration")
                .with_unit("ms")
                .with_description(
                    "Time from starting a chunk disk read batch until the chunk was available.",
                )
                .with_boundaries(CHUNK_GENERATION_BUCKETS.to_vec())
                .build(),
            chunk_load_missing: meter
                .u64_counter("pumpkin.world.chunk.load.missing")
                .with_unit("{chunk}")
                .with_description("Chunks not found on disk and queued for generation.")
                .build(),
            chunk_save: meter
                .f64_histogram("pumpkin.world.chunk.save.duration")
                .with_unit("ms")
                .with_description("Duration of writing a batch of chunks to disk.")
                .with_boundaries(CHUNK_GENERATION_BUCKETS.to_vec())
                .build(),
            chunk_save_request: meter
                .f64_histogram("pumpkin.world.save.request.duration")
                .with_unit("ms")
                .with_description("Time spent collecting dirty chunks and queueing a world save.")
                .with_boundaries(CHUNK_GENERATION_BUCKETS.to_vec())
                .build(),
            chunks_saved: meter
                .u64_counter("pumpkin.world.chunks.saved")
                .with_unit("{chunk}")
                .with_description("Chunks written to disk.")
                .build(),
        }
    }
}

struct PluginMetrics {
    event_duration: Histogram<f64>,
}

impl PluginMetrics {
    fn new(meter: &Meter) -> Self {
        Self {
            event_duration: meter
                .f64_histogram("pumpkin.plugins.event.duration")
                .with_unit("ms")
                .with_description("Time spent dispatching plugin event handlers.")
                .with_boundaries(EVENT_DURATION_BUCKETS.to_vec())
                .build(),
        }
    }
}

struct PlayerMetrics {
    players_joined: Counter<u64>,
    players_left: Counter<u64>,
    player_ping: Histogram<f64>,
    player_login_duration: Histogram<f64>,
    player_spawn_duration: Histogram<f64>,
    chunk_send_duration: Histogram<f64>,
}

impl PlayerMetrics {
    fn new(meter: &Meter) -> Self {
        Self {
            players_joined: meter
                .u64_counter("pumpkin.players.joined")
                .with_unit("{player}")
                .with_description("Players that completed login.")
                .build(),
            players_left: meter
                .u64_counter("pumpkin.players.left")
                .with_unit("{player}")
                .with_description("Players that disconnected.")
                .build(),
            player_ping: meter
                .f64_histogram("pumpkin.players.ping")
                .with_unit("ms")
                .with_description("Player round-trip latency samples.")
                .with_boundaries(PING_BUCKETS.to_vec())
                .build(),
            player_login_duration: meter
                .f64_histogram("pumpkin.players.login.duration")
                .with_unit("ms")
                .with_description("Time from accepting a connection to adding the player.")
                .with_boundaries(CONNECTION_DURATION_BUCKETS.to_vec())
                .build(),
            player_spawn_duration: meter
                .f64_histogram("pumpkin.players.spawn.duration")
                .with_unit("ms")
                .with_description(
                    "Time from starting player spawn until the spawn future completes.",
                )
                .with_boundaries(CONNECTION_DURATION_BUCKETS.to_vec())
                .build(),
            chunk_send_duration: meter
                .f64_histogram("pumpkin.players.chunk_send.duration")
                .with_unit("ms")
                .with_description(
                    "Time from a chunk becoming ready to being queued for the client.",
                )
                .with_boundaries(CHUNK_SEND_BUCKETS.to_vec())
                .build(),
        }
    }
}

struct NetworkMetrics {
    packets_received: Counter<u64>,
    packets_sent: Counter<u64>,
    bytes_received: Counter<u64>,
    bytes_sent: Counter<u64>,
    rate_limited: Counter<u64>,
    connection_timeouts: Counter<u64>,
}

impl NetworkMetrics {
    fn new(meter: &Meter) -> Self {
        Self {
            packets_received: meter
                .u64_counter("pumpkin.network.packets.received")
                .with_unit("{packet}")
                .with_description("Incoming packets decoded from clients.")
                .build(),
            packets_sent: meter
                .u64_counter("pumpkin.network.packets.sent")
                .with_unit("{packet}")
                .with_description("Outgoing packets queued for clients.")
                .build(),
            bytes_received: meter
                .u64_counter("pumpkin.network.received")
                .with_unit("By")
                .with_description("Payload bytes received from clients.")
                .build(),
            bytes_sent: meter
                .u64_counter("pumpkin.network.sent")
                .with_unit("By")
                .with_description("Framed bytes queued for clients.")
                .build(),
            rate_limited: meter
                .u64_counter("pumpkin.network.rate_limited")
                .with_unit("{connection}")
                .with_description("Connections kicked by the packet rate limiter.")
                .build(),
            connection_timeouts: meter
                .u64_counter("pumpkin.network.timeouts")
                .with_unit("{connection}")
                .with_description("Connections closed due to a keep-alive or join timeout.")
                .build(),
        }
    }
}

/// Cached OpenTelemetry instruments recorded from the tick, network and world paths.
pub struct ServerMetrics {
    tick: TickMetrics,
    world: WorldMetrics,
    players: PlayerMetrics,
    network: NetworkMetrics,
    plugins: PluginMetrics,
}

impl ServerMetrics {
    /// Creates the metric instruments for `meter`.
    #[must_use]
    pub fn new(meter: &Meter) -> Self {
        Self {
            tick: TickMetrics::new(meter),
            world: WorldMetrics::new(meter),
            players: PlayerMetrics::new(meter),
            network: NetworkMetrics::new(meter),
            plugins: PluginMetrics::new(meter),
        }
    }

    /// Creates no-op instruments used when observability is disabled.
    #[must_use]
    pub fn noop() -> Self {
        let provider = NoopMeterProvider::new();
        Self::new(&provider.meter("pumpkin"))
    }

    pub fn record_tick(&self, duration_nanos: i64, budget_nanos: i64) {
        self.tick.ticks.add(1, &[]);
        let duration_ms = nanos_to_millis(duration_nanos);
        self.tick.tick_duration.record(duration_ms, &[]);
        if budget_nanos > 0 && duration_nanos > budget_nanos {
            self.tick.tick_over_budget.add(1, &[]);
        }
    }

    pub fn record_tick_skip(&self, ticks: i64, behind_ms: i64) {
        if ticks > 0 {
            self.tick.ticks_skipped.add(ticks as u64, &[]);
        }
        if behind_ms > 0 {
            self.tick.tick_behind.record(behind_ms as f64, &[]);
        }
    }

    pub fn record_server_tick_phase(&self, phase: &'static str, duration: Duration) {
        if !duration.is_zero() {
            self.tick.server_tick_phase.record(
                duration_to_millis(duration),
                &[KeyValue::new("phase", phase)],
            );
        }
    }

    pub fn record_world_tick(
        &self,
        world: &'static str,
        total: Duration,
        phases: &[(&'static str, Duration)],
    ) {
        let world_attr = [KeyValue::new("world", world)];
        self.world
            .world_tick_duration
            .record(duration_to_millis(total), &world_attr);
        for &(phase, duration) in phases {
            self.world.world_tick_phase.record(
                duration_to_millis(duration),
                &[KeyValue::new("world", world), KeyValue::new("phase", phase)],
            );
        }
    }

    pub fn record_chunk_generation(
        &self,
        world: &'static str,
        stage: &'static str,
        duration: Duration,
    ) {
        self.world.chunk_generation.record(
            duration_to_millis(duration),
            &[KeyValue::new("world", world), KeyValue::new("stage", stage)],
        );
    }

    pub fn record_chunk_load(&self, world: &'static str, duration: Duration) {
        self.world.chunk_load.record(
            duration_to_millis(duration),
            &[KeyValue::new("world", world)],
        );
    }

    pub fn record_chunk_load_missing(&self, world: &'static str) {
        self.world
            .chunk_load_missing
            .add(1, &[KeyValue::new("world", world)]);
    }

    pub fn record_chunk_save(&self, world: &'static str, duration: Duration, chunks: usize) {
        let attrs = [KeyValue::new("world", world)];
        self.world
            .chunk_save
            .record(duration_to_millis(duration), &attrs);
        if chunks > 0 {
            self.world.chunks_saved.add(chunks as u64, &attrs);
        }
    }

    pub fn record_chunk_save_request(&self, world: &'static str, duration: Duration) {
        self.world.chunk_save_request.record(
            duration_to_millis(duration),
            &[KeyValue::new("world", world)],
        );
    }

    pub fn record_plugin_event(&self, event: &'static str, duration: Duration) {
        self.plugins.event_duration.record(
            duration_to_millis(duration),
            &[KeyValue::new("event", event)],
        );
    }

    pub fn record_chunk_send_duration(&self, edition: &'static str, duration: Duration) {
        self.players.chunk_send_duration.record(
            duration_to_millis(duration),
            &[KeyValue::new("edition", edition)],
        );
    }

    pub fn record_player_join(&self, edition: &'static str) {
        self.players
            .players_joined
            .add(1, &[KeyValue::new("edition", edition)]);
    }

    pub fn record_player_leave(&self, edition: &'static str) {
        self.players
            .players_left
            .add(1, &[KeyValue::new("edition", edition)]);
    }

    pub fn record_player_ping(&self, edition: &'static str, ping_ms: u32) {
        self.players
            .player_ping
            .record(f64::from(ping_ms), &[KeyValue::new("edition", edition)]);
    }

    pub fn record_login_duration(&self, edition: &'static str, duration: Duration) {
        self.players.player_login_duration.record(
            duration_to_millis(duration),
            &[KeyValue::new("edition", edition)],
        );
    }

    pub fn record_spawn_duration(&self, edition: &'static str, duration: Duration) {
        self.players.player_spawn_duration.record(
            duration_to_millis(duration),
            &[KeyValue::new("edition", edition)],
        );
    }

    pub fn record_packet_received(&self, edition: &'static str, bytes: usize) {
        let attrs = [KeyValue::new("edition", edition)];
        self.network.packets_received.add(1, &attrs);
        if bytes > 0 {
            self.network.bytes_received.add(bytes as u64, &attrs);
        }
    }

    pub fn record_packet_sent(&self, edition: &'static str, bytes: usize) {
        let attrs = [KeyValue::new("edition", edition)];
        self.network.packets_sent.add(1, &attrs);
        if bytes > 0 {
            self.network.bytes_sent.add(bytes as u64, &attrs);
        }
    }

    pub fn record_rate_limited(&self, edition: &'static str) {
        self.network
            .rate_limited
            .add(1, &[KeyValue::new("edition", edition)]);
    }

    pub fn record_connection_timeout(&self, edition: &'static str, reason: &'static str) {
        self.network.connection_timeouts.add(
            1,
            &[
                KeyValue::new("edition", edition),
                KeyValue::new("reason", reason),
            ],
        );
    }
}

fn duration_to_millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn nanos_to_millis(nanos: i64) -> f64 {
    nanos as f64 / 1_000_000.0
}
