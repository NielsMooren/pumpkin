use std::time::Duration;

use opentelemetry::KeyValue;
use opentelemetry::metrics::noop::NoopMeterProvider;
use opentelemetry::metrics::{Counter, Histogram, Meter, MeterProvider};

const TICK_DURATION_BUCKETS: &[f64] = &[
    0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 20.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0,
];
const TICK_LAG_BUCKETS: &[f64] = &[
    0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0,
];
const TICK_BEHIND_BUCKETS: &[f64] = &[
    100.0, 250.0, 500.0, 1000.0, 2000.0, 3000.0, 5000.0, 10_000.0, 30_000.0,
];
const PING_BUCKETS: &[f64] = &[
    1.0, 5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2000.0,
];

/// Cached OpenTelemetry instruments recorded from the tick and connection paths.
pub struct ServerMetrics {
    ticks: Counter<u64>,
    tick_duration: Histogram<f64>,
    tick_over_budget: Counter<u64>,
    ticks_skipped: Counter<u64>,
    tick_behind: Histogram<f64>,
    tick_lag: Histogram<f64>,
    world_tick_duration: Histogram<f64>,
    world_tick_phase: Histogram<f64>,
    players_joined: Counter<u64>,
    players_left: Counter<u64>,
    player_ping: Histogram<f64>,
}

impl ServerMetrics {
    /// Creates the metric instruments for `meter`.
    #[must_use]
    pub fn new(meter: &Meter) -> Self {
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
            tick_lag: meter
                .f64_histogram("pumpkin.server.tick.lag")
                .with_unit("ms")
                .with_description("Delay between the scheduled tick deadline and tick start.")
                .with_boundaries(TICK_LAG_BUCKETS.to_vec())
                .build(),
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
        }
    }

    /// Creates no-op instruments used when observability is disabled.
    #[must_use]
    pub fn noop() -> Self {
        let provider = NoopMeterProvider::new();
        Self::new(&provider.meter("pumpkin"))
    }

    pub fn record_tick(&self, duration_nanos: i64, budget_nanos: i64) {
        self.ticks.add(1, &[]);
        let duration_ms = nanos_to_millis(duration_nanos);
        self.tick_duration.record(duration_ms, &[]);
        if budget_nanos > 0 && duration_nanos > budget_nanos {
            self.tick_over_budget.add(1, &[]);
        }
    }

    pub fn record_tick_skip(&self, ticks: i64, behind_ms: i64) {
        if ticks > 0 {
            self.ticks_skipped.add(ticks as u64, &[]);
        }
        if behind_ms > 0 {
            self.tick_behind.record(behind_ms as f64, &[]);
        }
    }

    pub fn record_tick_lag(&self, lag_nanos: i64) {
        if lag_nanos > 0 {
            self.tick_lag.record(nanos_to_millis(lag_nanos), &[]);
        }
    }

    pub fn record_world_tick(
        &self,
        world: &'static str,
        total: Duration,
        phases: &[(&'static str, Duration)],
    ) {
        let world_attr = [KeyValue::new("world", world)];
        self.world_tick_duration
            .record(duration_to_millis(total), &world_attr);
        for &(phase, duration) in phases {
            self.world_tick_phase.record(
                duration_to_millis(duration),
                &[KeyValue::new("world", world), KeyValue::new("phase", phase)],
            );
        }
    }

    pub fn record_player_join(&self, edition: &'static str) {
        self.players_joined
            .add(1, &[KeyValue::new("edition", edition)]);
    }

    pub fn record_player_leave(&self, edition: &'static str) {
        self.players_left
            .add(1, &[KeyValue::new("edition", edition)]);
    }

    pub fn record_player_ping(&self, edition: &'static str, ping_ms: u32) {
        self.player_ping
            .record(f64::from(ping_ms), &[KeyValue::new("edition", edition)]);
    }
}

fn duration_to_millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn nanos_to_millis(nanos: i64) -> f64 {
    nanos as f64 / 1_000_000.0
}
