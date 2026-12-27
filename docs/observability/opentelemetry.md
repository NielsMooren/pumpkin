# OpenTelemetry observability for Pumpkin

Research notes, December 2026. Target tree: `upstream/master` at `ecc07101c`
(Pumpkin `0.3.0+26.4-26.70`, Rust 1.97). Crate versions were read from crates.io
on 2026-12-27. API snippets were compiled and run against a probe project on an
Apple M4 (mini #2); see "What was verified" at the end.

Goal: let a server operator pull memory, CPU, online players, tick counts,
missed ticks, tick duration, chunk/entity counts, network and plugin state into
an OpenTelemetry-compatible backend (Collector, Alloy, Prometheus, Grafana
Cloud, etc.), with negligible impact on the tick.

## TL;DR recommendation

Decision (2026-12-27): pull-based Prometheus scrape first, run on mini #2 in
Docker (OrbStack) and scraped over tailscale. OTLP/HTTP push stays the planned
secondary exporter for a collector, Grafana Cloud or traces later.

- Use the metrics signal only for the first cut. Build the exporter around
  `opentelemetry` 0.33.1, `opentelemetry_sdk` 0.33.1 and
  `opentelemetry-prometheus` 0.33.1 (plus `prometheus` 0.14), served through
  the axum dependency we already have. `exporter = "prometheus"` is the first
  mode to implement; keep `exporter = "otlp-http"` (adding `opentelemetry-otlp`
  0.33.1 with features `metrics`, `http-proto`, `reqwest-blocking-client`) as
  the second reader on the same provider.
- Keep `[observability]` disabled by default. Dependencies can be compiled in
  unconditionally: with no provider installed every instrument call is a no-op
  costing 2 to 3 ns, so there is no need to `#[cfg]` every call site.
- Cache instrument handles in one `ServerMetrics` struct. Use observable gauges
  for snapshots (players, chunks, entities, memory), synchronous
  counters/histograms for events (ticks, skipped ticks, packet counts, joins).
- Cover the five asked-for signals first: process RSS and CPU, online players,
  ticks processed, ticks skipped/over budget, tick duration histogram (MSPT).
  Then add per-world phase timings, chunk generation/IO, network and plugins.

## What Pumpkin already has

| Surface | Where | Notes |
| --- | --- | --- |
| `tracing` logs | `init_logger` in `crates/pumpkin-core/src/lib.rs:91`, `logging.rs` | Console plus gzip-rolled `logs/latest.log`. Not structured export. |
| tokio-console | `crates/pumpkin/src/main.rs:92`, cargo feature `console-subscriber` | Optional, opt-in at compile time. |
| `/tps`, `/tick`, `/perf`, `/debug` | `command/commands/{tps,tick,perf,debug}.rs`, `server/perf_profiler.rs`, `server/debug_profiler.rs` | Manual, console/chat only; `/perf` and `/debug` measure tick rate over a short window. |
| Anonymous heartbeat | `crates/pumpkin-core/src/telemetry.rs` | Every 5 minutes to `telemetry.pumpkinmc.org`: online players, plugin list, host OS/CPU model/cores, system-wide RAM used, anonymised player sessions. Not local, not scrapeable. `read_used_ram_mb` (`telemetry.rs:721`) reports **system** used memory, not process RSS. |
| Management server | `net/management/mod.rs:85` | axum WebSocket speaking vanilla MSMP. Not metrics, but the same axum stack can host a `/metrics` route. |
| Tick timing state | `Server::update_tick_times` (`server/mod.rs:2111`), `tick_times_nanos`, `aggregated_tick_times_nanos`, `tick_count` (`server/mod.rs:186-190`) | Rolling 100-tick array, MSPT helpers (`get_mspt` 2163, `get_tps` 2170). |
| World tick phase timings | `World::tick` (`world/mod.rs:1670`) | Already times packets/chunks/players/entities/block entities every tick, but only logs when the tick exceeds 50 ms (`world/mod.rs:1965`). |
| Overload skip | `server/ticker.rs:85`, `apply_overload_skip` (`ticker.rs:159`) | Vanilla `Can't keep up!` skip. Returns `(behind_ms, ticks)`; currently only used for a warning log. |
| Host info | `telemetry.rs:682` (`static_host_info`) and `read_used_ram_mb` | `sysinfo` 0.40 is already a dependency (`system` feature; the process API is available too). |

Two subtleties worth knowing before exporting:

- `Server::get_tps()` is `1000 / mspt`, not wall-clock ticks per second. With
  a healthy 5 ms MSPT it returns 200; `/tps` caps it with `min(config.tps)`.
  For observability, export a tick counter and derive TPS with
  `rate(pumpkin_server_ticks_total[1m])`, and export the tick duration
  histogram for MSPT. Do not export `get_tps()`.
- "Ticks missed" has two meanings in Pumpkin: ticks dropped by the vanilla
  overload skip (`apply_overload_skip` returns the count), and ticks whose work
  exceeded the tick budget. Export both (see catalogue).

## Rust OpenTelemetry ecosystem as of 2026-12

| Crate | Version | License | Notes |
| --- | --- | --- | --- |
| `opentelemetry` | 0.33.1 | Apache-2.0 | API. MSRV 1.75. Features `trace`, `metrics`, `logs`, `internal-logs`. |
| `opentelemetry_sdk` | 0.33.1 | Apache-2.0 | `SdkMeterProvider`, `PeriodicReader`, resource. Feature `metrics`. |
| `opentelemetry-otlp` | 0.33.1 | Apache-2.0 | OTLP exporter. Default features include `http-proto`, `reqwest-blocking-client`, `trace`, `metrics`, `logs`, `internal-logs`; set `default-features = false` and pick only what you need. |
| `opentelemetry-semantic-conventions` | 0.33.1 | Apache-2.0 | Process/system metric constants sit behind `semconv_experimental` and are marked Development. |
| `opentelemetry-prometheus` | 0.33.1 | Apache-2.0 | Bridges SDK metrics to `prometheus` 0.14 registry for text scraping. |
| `tracing-opentelemetry` | 0.34.0 | MIT | Pairs with `opentelemetry` 0.33. Spans plus a stringly `MetricsLayer`; no logs bridge. |
| `opentelemetry-appender-tracing` | 0.33.1 | Apache-2.0 | Bridges `tracing` events to OTel logs; separate from `tracing-opentelemetry`. |
| `opentelemetry-stdout` | 0.33.2 | Apache-2.0 | Useful for debugging exports without a collector. |
| `sysinfo` | 0.40.5 | MIT | Already in the workspace. |

Community crates `opentelemetry-instrumentation-process` 0.3.0,
`opentelemetry-system-metrics` 0.32.0 and `runtime-otel-metrics` 0.2.0 exist but
lag the current SDK line and overlap with `sysinfo`, which Pumpkin already
ships. Writing the process/host gauges directly against `sysinfo` is a few
dozen lines and avoids another dependency.

`opentelemetry-proto` 0.33.1 ships generated protobuf types. Building both the
HTTP and gRPC exporters needed no `protoc` (verified on a machine without it).
The workspace's Rust 1.97 satisfies the 1.75 MSRV.

Alternatives, if OTEL as a whole turns out to be more than needed:
`metrics` 0.25.1 with `metrics-exporter-prometheus` 0.19.0 (lighter, Prometheus
only, macro-friendly), or `prometheus-client` 0.26.0. They do not give the
multi-signal collector pipeline OTEL does.

## Transport and runtime behaviour

### OTLP/HTTP protobuf with `reqwest-blocking-client` (secondary, for collector/cloud later)

```toml
opentelemetry = { version = "0.33.1", default-features = false, features = ["metrics"] }
opentelemetry_sdk = { version = "0.33.1", default-features = false, features = ["metrics"] }
opentelemetry-otlp = { version = "0.33.1", default-features = false, features = ["metrics", "http-proto", "reqwest-blocking-client"] }
```

- Adds 9 crates to the `pumpkin-core` dependency closure (measured with
  `cargo tree` against the workspace): `opentelemetry`, `opentelemetry_sdk`,
  `opentelemetry-otlp`, `opentelemetry-proto`, `opentelemetry-http`, `prost`,
  `prost-derive`, `itertools`, `anyhow`. `reqwest` 0.13.5 is already in the
  workspace and unifies cleanly; no duplicate `hyper`/`tokio`/`rustls`/`axum`.
- Verified working inside `#[tokio::main]`: the SDK's `PeriodicReader` spawns
  its own OS thread, builds a blocking reqwest client and POSTs
  `application/x-protobuf` payloads to `/v1/metrics`. Nothing runs on a tokio
  worker.
- The default `PeriodicReader` explicitly does **not** support the async
  `reqwest-client` / `hyper-client` exporters (only `grpc-tonic` or
  `reqwest-blocking-client`; the experimental async periodic reader is behind
  `experimental_metrics_periodicreader_with_async_runtime`). Do not enable
  `reqwest-client` with the default reader.
- Plain HTTP to a local collector avoids TLS entirely. If HTTPS is needed, add
  the `reqwest-rustls` exporter feature; in reqwest 0.13.5 that turns on
  `reqwest/rustls`, which uses aws-lc-rs, matching the rustls provider Pumpkin
  installs in `main.rs`. Worth a quick test before relying on it.

### OTLP/gRPC with `grpc-tonic`

```toml
opentelemetry-otlp = { version = "0.33.1", default-features = false, features = ["metrics", "grpc-tonic"] }
```

- Adds 18 crates to the `pumpkin-core` closure: `tonic` 0.14.11, `tonic-prost`,
  `tonic-types`, `prost`, `prost-types`, `prost-derive`, `h2`,
  `hyper-timeout`, `tokio-stream`, `pin-project`, `pin-project-internal`,
  `fnv`, `itertools`, `anyhow` and the four `opentelemetry` crates. Still no
  duplicate major versions of `hyper`, `tokio`, `axum` or `rustls`.
- Standard OTLP on port 4317. The meter provider must be built inside a tokio
  runtime (Pumpkin is), because the tonic channel binds to it while the
  `PeriodicReader` thread blocks on the export future.
- TLS features: `tls-aws-lc` (matches Pumpkin's provider), plus
  `tls-roots` or `tls-webpki-roots`.
- Pick this when the collector or backend expects gRPC or when HTTPS auth is
  needed and you want tonic's TLS configuration. Otherwise HTTP/protobuf is
  smaller and simpler.

### Prometheus scrape via `opentelemetry-prometheus` (chosen for the homelab)

- `opentelemetry-prometheus` 0.33.1 exports SDK metrics into a
  `prometheus::Registry` (pulls `prometheus` 0.14 + `once_cell`). Serve
  `registry.gather()` with `TextEncoder` on axum, e.g. a `/metrics` route on a
  small listener next to the management server (`net/management/mod.rs:85` is
  the existing axum pattern).
- Verified output shows the SDK's Prometheus naming: dots become underscores,
  counter gets `_total`, histogram unit `ms` becomes
  `_milliseconds_bucket`, and unit `"1"` becomes a `_ratio` suffix
  (`pumpkin_server_ticks_ratio_total`). Pick units accordingly (`{tick}` for
  counts rather than `"1"`). `otel_scope_name="pumpkin"` is added as a label,
  and a `target_info` metric carries the resource.
- Pull model, no collector needed; no authentication unless you add it. Bind to
  localhost or a private interface.

### Example setup (tested API)

```rust
use std::time::Duration;

use opentelemetry::KeyValue;
use opentelemetry::metrics::MeterProvider;
use opentelemetry_otlp::{MetricExporter, WithExportConfig};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::metrics::{PeriodicReader, SdkMeterProvider};

fn init_meter_provider(endpoint: &str, interval: Duration) -> Result<SdkMeterProvider, Box<dyn std::error::Error>> {
    let exporter = MetricExporter::builder()
        .with_http()
        .with_endpoint(endpoint)
        .with_timeout(Duration::from_secs(5))
        .build()?;
    let reader = PeriodicReader::builder(exporter)
        .with_interval(interval)
        .build();
    let resource = Resource::builder()
        .with_service_name("pumpkin")
        .with_attribute(KeyValue::new("service.version", env!("CARGO_PKG_VERSION")))
        .build();
    Ok(SdkMeterProvider::builder()
        .with_resource(resource)
        .with_reader(reader)
        .build())
}
```

Instruments, with the API shape verified in the probe:

```rust
let meter = provider.meter("pumpkin");

let ticks = meter
    .u64_counter("pumpkin.server.ticks")
    .with_unit("{tick}")
    .with_description("Server ticks processed")
    .build();

let tick_duration = meter
    .f64_histogram("pumpkin.server.tick.duration")
    .with_unit("ms")
    .with_boundaries(vec![1.0, 2.0, 5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0])
    .build();

let online = meter
    .i64_observable_gauge("pumpkin.players.online")
    .with_unit("{player}")
    .with_callback(|obs| {
        obs.observe(4, &[KeyValue::new("edition", "java")]);
        obs.observe(0, &[KeyValue::new("edition", "bedrock")]);
    })
    .build();

ticks.add(1, &[]);
tick_duration.record(12.3, &[KeyValue::new("world", "overworld")]);
```

Runtime constraints that matter:

- **Do not use `global::meter` before the provider is installed.** The global
  meter captures the provider at call time; meters obtained before
  `set_meter_provider` stay no-op forever (`opentelemetry/src/global/metrics.rs`
  says so). Either set the provider before constructing `Server`, or own the
  provider inside `Server` and build the instruments from
  `provider.meter("pumpkin")`. The second option avoids process-global state and
  works for embedded servers and `GameTest`.
- **Observable callbacks run on the reader thread at each collection**, not on
  the tick thread. They must not panic: a panic kills the reader thread and
  stops all future exports (documented on `PeriodicReader`). They must not take
  tick-path mutexes for long; reading `ArcSwap` snapshots, atomics and
  `DashMap::len` is fine. Capture `Weak<Server>` (not `Arc<Server>`) to avoid a
  provider -> callback -> server -> provider cycle.
- **Shutdown flushes.** Call `provider.shutdown()` on the way out so the last
  interval is exported; `PeriodicReader` warns that calling `shutdown()` from
  the main thread of a current-thread tokio runtime deadlocks. Pumpkin's
  runtime is multi-thread and the ticker runs on its own OS thread, so either
  the end of `dedicated_server::run` (after `pumpkin_server.start().await`
  returns) or `spawn_blocking` works.
- **Export timeout default is 10 s**, with internal retry/backoff; configured
  with `with_timeout`. Failed exports drop that interval's snapshot; they never
  block the tick because the reader thread is separate. Keep the timeout short
  (2 to 5 s) so shutdown is not delayed by an unreachable collector.
- **Headers/auth** for cloud backends: `WithHttpConfig::with_headers(map)` or
  the `OTEL_EXPORTER_OTLP_HEADERS` env var; gRPC uses
  `WithTonicConfig::with_metadata`. `with_compression` needs `gzip-http` or
  `gzip-tonic`.
- The global meter provider is per process. If the provider lives on `Server`,
  two embedded servers export independently; that is the cleanest model for
  `GameTest` and the headless bot tests.

## Measured overhead

Single-thread release microbenchmark, Apple M4 (mini #2), Rust stable 1.97,
opentelemetry 0.33.1 with a `PeriodicReader` (no export during the run):

| Operation | ns/op |
| --- | --- |
| no-op `Counter::add` (no provider) | 2.7 |
| no-op `Histogram::record` | 2.0 |
| SDK `Counter::add`, no attributes | 9.3 |
| SDK `Counter::add`, 1 attribute | 31.7 |
| SDK `Histogram::record`, no attributes | 8.0 |
| SDK `Histogram::record`, 1 attribute | 27.5 |
| SDK `Gauge::record`, 1 attribute | 22.8 |
| `KeyValue::new("world", "overworld")` | 1.4 |
| `vec![KeyValue::new(...)]` allocation | 13.2 |

A tick recording one counter, one histogram and one gauge with static attribute
slices costs well under 100 ns, against a 50 ms budget. The cost that adds up is
building `Vec<KeyValue>` or formatting strings per event: build attribute arrays
once (static/const) and reuse slices.

Toy release binary sizes (empty crate, default Cargo release profile; includes
the toy's tokio/reqwest where relevant): SDK only 1.38 MB, +Prometheus exporter
2.67 MB, +OTLP gRPC 3.54 MB, +OTLP HTTP 3.58 MB. Pumpkin already contains tokio,
reqwest, hyper, axum and sysinfo, so the real delta should be smaller; measure
the actual release binary after wiring, and repeat with and without the feature
if that matters.

## Proposed design for Pumpkin

### Configuration

Add a top-level `[observability]` section next to `[telemetry]` in
`PumpkinConfig` (`crates/pumpkin-config/src/lib.rs:83`). Telemetry is handled
manually in `FromToml` (`lib.rs:102`); follow that pattern. Sketch:

```toml
[observability]
enabled = false
exporter = "prometheus"         # "prometheus" | "otlp-http" | "otlp-grpc"
prometheus_address = "100.68.183.75:25586"  # mini #1 tailscale; bind tailscale IP, not 0.0.0.0
# endpoint = "http://127.0.0.1:4318/v1/metrics"  # used by otlp-http
interval_secs = 15
timeout_secs = 5
service_name = "pumpkin"
# headers = { authorization = "Bearer ..." }
```

Validate bounds without panicking on user input (`interval_secs >= 1`,
`timeout_secs >= 1`, duration clamps) and reject a malformed endpoint at startup
with a warning and disabled exporter rather than a crash. Keep defaults
disabled: the heartbeat telemetry is opt-out, a metrics exporter needs an
endpoint the user has set up.

### Ownership and wiring

- New module `crates/pumpkin-core/src/observability/` (or a small
  `pumpkin-metrics` crate if chunk metrics are added; see below), holding:
  - `ObservabilityConfig` (in `pumpkin-config`),
  - provider construction/guard,
  - `ServerMetrics`, a plain struct of cached instrument handles plus static
    attribute slices (`EDITION_JAVA`, `DIMENSION_*`),
  - host/process metric collection using `sysinfo`.
- `Server` owns `Option<ObservabilityGuard>` (provider + handle) and
  `Arc<ServerMetrics>` (always present; no-op handles when disabled). Build the
  provider in `Server::new` from the new config (or accept a guard parameter),
  then build instruments from `provider.meter("pumpkin")`. Register observable
  gauges right after `Arc<Server>` is created in `Server::new`, closing over
  `Arc::downgrade(&server)`.
- `PumpkinServer::shutdown` (`lib.rs:594`) or `dedicated_server::run` after
  `start().await` flushes and shuts the provider down.
- Only the dedicated server enables it via config by default; `GameTest` and
  embedded servers get no-op instruments unless a host supplies a provider.
- If chunk generation and IO metrics are included, `pumpkin-world` cannot
  depend on `pumpkin-core`. Two options: small shared `pumpkin-metrics` crate
  (depends only on `opentelemetry`) with a `Weak`/optional handle stored on
  `Level` (`Level::from_root_folder_with_generator` and friends, 3 production
  call sites in `server/mod.rs`), or an atomic counter/stat block on `Level`
  that core scrapes in observable callbacks. Prefer the handle if several world
  instruments are added; keep it simple if it is only a couple of counters.

### Hook points in the code

| Signal | Hook | Current code |
| --- | --- | --- |
| ticks processed, tick duration | `Server::update_tick_times` | `server/mod.rs:2111`, called once per loop from `ticker.rs:135` |
| ticks skipped / behind | `apply_overload_skip` result in ticker loop | `ticker.rs:85` (returns `(behind_ms, ticks)`), log at `ticker.rs:89` |
| tick budget overrun | same place, compare duration to `nanoseconds_per_tick()` | `ticker.rs:61-135` |
| tickrate / frozen / sprinting | observable gauges from `tick_rate_manager` | `server/tick_rate_manager.rs` |
| world tick + phases | `World::tick`; timers already exist | `world/mod.rs:1670`, phases at 1678/1720/1732/1766/1914, total at 1962 |
| online players | observable gauge; joins/leaves counters | `server/mod.rs:1889` (`get_player_count`), `add_player` 1222, `remove_player` 1468; `ClientPlatform` for edition |
| ping | histogram on keep-alive reply | `net/java/play/keep_alive.rs:61-85` (`player.ping` field `entity/player.rs:787`) |
| worlds / chunks / entities | observable gauges | `worlds` list on `Server`; `Level::loaded_chunk_count` `pumpkin-world/src/level.rs:638`; `world.entities` `world/mod.rs:368`; `world.players` 361; `world.active_chunks` 424; `world.block_entities` 440 |
| chunk generation | counter + duration around generation | `pumpkin-world/src/chunk_system/worker_logic.rs:333` (`run_generation`) |
| chunk IO | batch count + duration in read/write workers | `worker_logic.rs:125` (`io_read_work`), `270` (`io_write_work`) |
| connections | accepted/closed, active | `lib.rs:241` (`serve_java_connection`), accept loop `lib.rs:644`; Bedrock map `lib.rs:536` |
| packets in/out | counters (+ optional bytes) | Java read `net/java/mod.rs:348` (`read_player_packet`), dispatch `player.rs:3510` (`process_inbound_packets`); outgoing queue `net/java/mod.rs:1137` / `1152` |
| plugins | active plugin count gauge | `plugin/mod.rs:2030` (`active_plugins_telemetry`) |
| scheduled functions | queue depth gauge | `server/scheduler.rs` (`ScheduledFunctionQueue`) |
| process/host | observable gauges via sysinfo | `sysinfo` already used in `telemetry.rs:682-725` |

## Metric catalogue

Names follow OpenTelemetry semantic conventions where they exist and a
`pumpkin.` namespace otherwise. Units are UCUM (`By`, `s`, `ms`, `1`,
`{tick}` etc.); this matters because the Prometheus exporter and collector
rewrite names from units. Attributes stay low-cardinality; never label by
player name/UUID, chunk coordinates, entity UUID or packet payload.

### Process and host (standard names)

| Metric | Instrument | Unit | Attributes | Source |
| --- | --- | --- | --- | --- |
| `process.cpu.time` | counter | `s` | `cpu.mode` (optional; sysinfo does not split modes, so a single total mode or utilization gauge is easier) | sysinfo process refresh |
| `process.cpu.utilization` | gauge | `1` | none | delta of process CPU time over elapsed time, divided by cores (semconv definition) |
| `process.memory.usage` | gauge or up-down counter | `By` | none | RSS (`Process::memory()`); the headline "memory usage" |
| `process.memory.virtual` | gauge | `By` | none | `Process::virtual_memory()` |
| `process.thread.count` | gauge | `{thread}` | none | `Process::tasks()` count or `/proc/self/status` |
| `process.unix.file_descriptor.count` | gauge | `{file_descriptor}` | none | unix only; `/proc/self/fd` or sysinfo |
| `process.uptime` | gauge | `s` | none | process start time |
| `system.cpu.utilization` | gauge | `1` | none (or `cpu.logical_number` opt-in) | `System::global_cpu_usage()` after `refresh_cpu_usage()` |
| `system.memory.usage` | gauge | `By` | `system.memory.state` (used/free) | `used_memory` / `total_memory` (same as heartbeat today) |
| `system.uptime` | gauge | `s` | none | `System::uptime()` |

The semconv process/system names are marked Development and live behind
`semconv_experimental` in the conventions crate, but they are widely understood
and stable in practice. Using them means off-the-shelf dashboards and the
Collector's host-metrics mappings line up. Refresh the cached `sysinfo::System`
on the reader callback (or a small timer), not on the tick: a full
`System::new_all()` is tens of milliseconds, fine on the reader thread every 15
to 60 seconds, not fine in the tick.

### Server and ticks

| Metric | Instrument | Unit | Attributes | Where |
| --- | --- | --- | --- | --- |
| `pumpkin.server.ticks` | counter | `{tick}` | none | +1 per processed tick in `update_tick_times` (covers normal, sprint and frozen loop ticks). Real TPS = `rate(...[1m])`. |
| `pumpkin.server.tick.duration` | histogram | `ms` | none (optionally `sprinting`) | `tick_duration_nanos` from `update_tick_times`. Boundaries around the 50 ms budget: 1, 2, 5, 10, 20, 25, 50, 100, 250, 500, 1000 ms. |
| `pumpkin.server.ticks.skipped` | counter | `{tick}` | none | `ticks` from `apply_overload_skip` when it jumps the deadline. This is the literal vanilla "ticks missed". |
| `pumpkin.server.tick.behind` | histogram | `ms` | none | `behind_ms` on the same overload event (rate-limited by vanilla to one per 10 s + 100 ticks). For continuous catch-up lag, record `now - next_tick_nanos` at loop start when positive; that shows sub-skip lag too. |
| `pumpkin.server.tick.over_budget` | counter | `{tick}` | none | +1 when tick duration exceeds `nanoseconds_per_tick()` (50 ms at 20 TPS). Separate from vanilla's skipped ticks so "missed budget" and "dropped tick" can be queried independently. |
| `pumpkin.server.tickrate` | gauge | `Hz` | none | `tick_rate_manager.tickrate()` (`/tick rate`). |
| `pumpkin.server.frozen` | gauge | `1` | none | 1 while `/tick freeze` is active. |
| `pumpkin.server.sprinting` | gauge | `1` | none | 1 during `/tick sprint`. |
| `pumpkin.server.worlds` | gauge | `{world}` | none | length of `Server::worlds`. |
| `pumpkin.server.plugins` | gauge | `{plugin}` | none | active plugin count (`plugin/mod.rs:2030`). |
| `pumpkin.server.scheduled_functions` | gauge | `{scheduled_function}` | none | queue length in `ScheduledFunctionQueue`. |

World-level phase timings. `World::tick` already measures every phase for the
slow-tick log, so exporting them costs only histogram records:

| Metric | Instrument | Unit | Attributes | Where |
| --- | --- | --- | --- | --- |
| `pumpkin.world.tick.duration` | histogram | `ms` | `world` (`overworld`, `the_nether`, `the_end`) | total time of `World::tick` |
| `pumpkin.world.tick.phase.duration` | histogram | `ms` | `world`, `phase` (`packets`, `chunks`, `players`, `entities`, `block_entities`) | existing `packet_elapsed`, `chunk_elapsed`, `player_elapsed`, `entity_elapsed`, `block_entity_elapsed`. One instrument with bounded `phase` is easier to query than six names; cardinality is at most 3 x 5 series. |

Recording per-world phases on every tick is three extra histograms per world
per tick (roughly 100 ns each with attributes); still negligible, but keep the
option to gate the phase breakdown if profiling ever says otherwise.

### Players

| Metric | Instrument | Unit | Attributes | Where |
| --- | --- | --- | --- | --- |
| `pumpkin.players.online` | observable gauge | `{player}` | `edition` (`java`, `bedrock`) | walk worlds in callback, skip `SimulatedPlayer` like `get_player_count`. |
| `pumpkin.players.max` | observable gauge | `{player}` | none | configured max players (heartbeat's edition combination logic in `telemetry.rs`). |
| `pumpkin.players.joined` | counter | `{player}` | `edition` | successful joins in `add_player` (after admission, not on failed login). |
| `pumpkin.players.left` | counter | `{player}` | `edition` | `remove_player` or the end of `serve_java_connection`; keep join/leave paired. |
| `pumpkin.players.ping` | histogram | `ms` | none | record the computed `ping` in `handle_keep_alive`. Boundaries 1, 5, 10, 25, 50, 100, 250, 500, 1000 ms. No player label. |

### World, chunks and entities

| Metric | Instrument | Unit | Attributes | Source |
| --- | --- | --- | --- | --- |
| `pumpkin.world.players` | observable gauge | `{player}` | `world` | `world.players.load().len()` (includes simulated players; filter if it matters). |
| `pumpkin.world.entities` | observable gauge | `{entity}` | `world` | `world.entities.load().len()` (players are separate). |
| `pumpkin.world.block_entities` | observable gauge | `{block_entity}` | `world` | sum of the inner maps in `world.block_entities` (DashMap by chunk); or count ticking ones only. |
| `pumpkin.world.chunks.loaded` | observable gauge | `{chunk}` | `world` | `Level::loaded_chunk_count()` (`level.rs:638`) or `loaded_chunks.len()`. |
| `pumpkin.world.chunks.active` | observable gauge | `{chunk}` | `world` | `world.active_chunks` (`world/mod.rs:424`), read lock briefly. |
| `pumpkin.world.chunk_generation.count` | counter | `{chunk}` | `world`, `stage` (bounded `StagedChunkEnum`), `result` (`ok`, `failed`) | wrap `run_generation` (`worker_logic.rs:333`). |
| `pumpkin.world.chunk_generation.duration` | histogram | `ms` | `world`, `stage` | same wrapper. Boundaries in ms up to a few seconds (generation can be the slowest path). |
| `pumpkin.world.chunk_io.load.duration` | histogram | `ms` | `world` | around batch fetch in `io_read_work` (`worker_logic.rs:125`). |
| `pumpkin.world.chunk_io.load.chunks` | counter | `{chunk}` | `world` | batch length read. |
| `pumpkin.world.chunk_io.save.duration` | histogram | `ms` | `world` | around `save_chunks` in `io_write_work` (`worker_logic.rs:270`). |
| `pumpkin.world.chunk_io.save.chunks` | counter | `{chunk}` | `world` | saved batch length. |

Chunk metrics need the shared-handle approach described under ownership,
because the workers run in `pumpkin-world`. If the first PR avoids that, the
observable gauges above already cover loaded/active chunks and entity counts
without touching `pumpkin-world`.

### Network

| Metric | Instrument | Unit | Attributes | Where |
| --- | --- | --- | --- | --- |
| `pumpkin.network.connections` | up-down counter (or accepted/closed counters) | `{connection}` | `edition` | +1 when a client is accepted, -1 when its connection task ends (`lib.rs:241`, accept loop `lib.rs:644`, Bedrock connect/disconnect). Prefer separate `accepted`/`closed` counters plus an observable gauge if tracking every close path is fragile. |
| `pumpkin.network.packets.received` | counter | `{packet}` | `edition` (optionally `packet` name) | Java: `read_player_packet` (`net/java/mod.rs:348`) after successful decode; Bedrock equivalent. Start with `edition` only; packet-type labels multiply series (bounded by protocol packet set, but noisy). |
| `pumpkin.network.packets.sent` | counter | `{packet}` | `edition` | Java: `queue_outgoing`/writer (`net/java/mod.rs:954`, `1152`) or `encode_packet`; count cancelled `PacketSentEvent` packets consistently or at the writer. |
| `pumpkin.network.bytes.received` | counter | `By` | `edition` | `RawPacket.payload.len()` is payload bytes only (no frame header); label/describe it as payload or add framing length if precision matters. |
| `pumpkin.network.bytes.sent` | counter | `By` | `edition` | serialized packet length at enqueue/write. |
| `pumpkin.network.rate_limited` | counter | `{client}` | `edition` | in `read_player_packet` when `packet_limiter.check_packet()` fails. |
| `pumpkin.network.keepalive.timeouts` | counter | `{client}` | `edition` | timeout branch of the keep-alive loop. |

Bytes/packet counters have per-packet overhead (one atomic add per packet); if
packet rates are high, consider recording them on the outgoing writer thread
where the length is already known, and keep the counters in the same struct so
a disabled deployment pays only a no-op call.

### Plugins and other server work (nice to have)

- `pumpkin.plugins.active` gauge (attributes: none or `language`/`loader` if
  low cardinality) from `active_plugins_telemetry`.
- Plugin tick time: `pumpkin.plugin.tick.duration` histogram with `plugin`
  attribute during `plugin_manager.tick_loaders`; only worth it with few
  plugins.
- Datapack `#minecraft:tick` function duration: wrap `execute_function` in
  `Server::tick_worlds` (`server/mod.rs:2072`).
- Scheduled-function work: `pumpkin.scheduled_functions.executed` counter.
- Autosave duration / failures: around `player_data_storage.tick` and world
  saves, if operators keep asking where the spikes come from.

## Optional next steps: traces and logs

- **Traces** via `tracing-opentelemetry` 0.34.0. Attach an OTel layer to the
  existing `tracing_subscriber` registry in `init_logger`. Useful spans:
  chunk generation batches, command execution, plugin calls, login sequence.
  Avoid a span per entity tick or per packet; 20 tick spans per second with no
  children adds volume without answering questions. `tracing-opentelemetry`
  also has a `MetricsLayer` that turns specially named tracing events into
  metrics, but it looks instruments up in an `RwLock<HashMap>` per event and
  uses string event fields; direct meter calls with cached handles are cheaper
  and typed.
- **Logs** via `opentelemetry-appender-tracing` 0.33.1 with
  `SdkLoggerProvider` + OTLP log exporter. The server already has console and
  file logs; shipping them to a collector duplicates volume and risks sending
  player-authored text (chat, names) off-box. If added, keep it opt-in, apply
  the same sanitisation as the file logger, and decide explicitly whether
  INFO or WARN+ goes out.
- Order: metrics first, then traces for a few slow paths, logs last (or never).

## Collector and queries

Minimal collector config (contrib image, any current version) receiving OTLP
and exposing Prometheus scrape on 8889:

```yaml
receivers:
  otlp:
    protocols:
      grpc:
        endpoint: 0.0.0.0:4317
      http:
        endpoint: 0.0.0.0:4318

exporters:
  prometheus:
    endpoint: 0.0.0.0:8889

service:
  pipelines:
    metrics:
      receivers: [otlp]
      exporters: [prometheus]
```

Point Prometheus or Grafana Alloy at `:8889/metrics`; with Grafana Cloud or
Alloy you can instead use `otlphttp`/`prometheusremotewrite` exporters directly
and skip a separate Prometheus scrape. The collector's default Prometheus name
translation turns `pumpkin.server.tick.duration` (ms) into
`pumpkin_server_tick_duration_milliseconds_bucket`, `...ticks` into
`pumpkin_server_ticks_total`, and memory `By` into `_bytes`; check the exact
names on your collector version once and write dashboards against those.

## Homelab deployment (chosen setup)

Running since 2026-12-27 on mini #2 (`Niels-Mac-mini-2.local`), in OrbStack
Docker, deployed via CLI (`~/.orbstack/bin/docker`, PATH added by OrbStack's
`.zprofile` hook):

- Stack directory: `~/observability/` (`compose.yaml`, `prometheus.yml`,
  `grafana/provisioning/datasources/prometheus.yml`, `.env` with the Grafana
  admin password mode 600, `README.md`).
- Prometheus `prom/prometheus:v3.17.0`, container `obs-prometheus`, retention
  90 days, volume `observability_prometheus-data`, bound to
  `100.115.91.6:9090` (mini #2 tailscale IP only).
- Grafana `grafana/grafana:13.4.1`, container `obs-grafana`, volume
  `observability_grafana-data`, bind `100.115.91.6:3000`, admin user `admin`,
  password from `~/observability/.env`, Prometheus datasource provisioned at
  `http://prometheus:9090`.
- `prometheus.yml` jobs: `prometheus` (self-scrape) and `pumpkin` targeting
  `100.68.183.75:25586` (mini #1 tailscale IP, `metrics_path: /metrics`).
  Target is currently DOWN until Pumpkin's exporter exists; `up{job="pumpkin"}`
  is the readiness check when the implementation lands.
- Healthchecks on both containers (diagnostic only; `restart: unless-stopped`
  is the recovery path). Restart policy verified with a non-zero-exit test
  container (RestartCount incremented and it kept running); `docker kill`
  counts as a manual stop and does not restart, which is Docker semantics, not
  a misconfiguration.
- OrbStack installed via `brew install --cask orbstack` (2.3.1), `orbctl start`
  run, `orbctl config set app.start_at_login true`. Boot survival of the stack
  itself was not tested with a reboot.
- Reaching the stack: only on mini #2's tailscale address; verified HTTP 200
  for Prometheus and Grafana from mini #1 over tailscale (100.68.183.75 →
  100.115.91.6). Not exposed on LAN/localhost.

Example PromQL for the initial set (adjust names to your collector's
translation):

```promql
# Real TPS (ticks actually processed per second)
rate(pumpkin_server_ticks_total[1m])

# Missed ticks: ticks dropped by the overload skip, per minute
increase(pumpkin_server_ticks_skipped_total[5m])

# Tick budget overruns (ticks whose work exceeded 50 ms)
increase(pumpkin_server_tick_over_budget_total[5m])

# MSPT p50 / p99
histogram_quantile(0.50, sum(rate(pumpkin_server_tick_duration_milliseconds_bucket[5m])) by (le))
histogram_quantile(0.99, sum(rate(pumpkin_server_tick_duration_milliseconds_bucket[5m])) by (le))

# Where a slow world tick goes
histogram_quantile(0.99, sum(rate(pumpkin_world_tick_phase_duration_milliseconds_bucket[5m])) by (le, world, phase))

# Players online
sum(pumpkin_players_online)

# Process memory (RSS) and CPU
process_memory_usage_bytes
process_cpu_utilization_ratio

# Loaded chunks and entities per world
pumpkin_world_chunks_loaded
pumpkin_world_entities
```

## Suggested implementation plan

Keep PRs small and testable one at a time:

1. **Prometheus exporter, config and host metrics.** `[observability]` config
   section; `ObservabilityGuard` + `ServerMetrics` with provider ownership on
   `Server`; `opentelemetry-prometheus` reader and an axum `/metrics` route on
   `prometheus_address`; process/host gauges (memory, CPU, threads, fds,
   uptime) and observable count gauges for worlds/players/chunks/entities;
   no-op path when disabled. Verification: boot mini #1 with the config above,
   `curl http://100.68.183.75:25586/metrics`, confirm
   `up{job="pumpkin"} == 1` in Prometheus on mini #2; boot with
   `enabled = false` and confirm no listener is created and the no-op path
   costs nothing measurable.
2. **Server and player metrics.** Tick counter, tick duration histogram,
   skipped/behind/over-budget counters from `ticker.rs`; world tick phase
   histograms; join/leave counters; online gauge per edition; ping histogram.
3. **Chunk generation and IO metrics.** Shared handle for `pumpkin-world`
   (small `pumpkin-metrics` crate or `Level` handle); generation and IO
   counters/histograms.
4. **Network and plugin metrics.** Packets/bytes/connections, rate-limit and
   keep-alive counters, plugin count (and optional per-plugin tick time).
5. **Later: OTLP/HTTP exporter mode** (`opentelemetry-otlp`, 9 extra crates)
   as a second reader for a collector, Grafana Cloud or traces/logs. Optional
   Grafana dashboard JSON provisioned in `~/observability/grafana/provisioning`
   once the first metrics are live.

Each step can be reviewed against the metric catalogue above. Per the repo's
testing rules, metric plumbing does not need unit tests; verify by booting a
server, pointing it at a mock collector or Prometheus scrape, and reading the
exported series. A TOML parse/default test for the new config section fits next
to the existing telemetry config tests.

## Open questions for implementation

Resolved:
- Backend: pull-based Prometheus scrape, run in Docker (OrbStack) on mini #2
  and scraped over tailscale. Stack is live in `~/observability/`; OTLP/HTTP
  is the later secondary mode.
- Prometheus scrape endpoint: yes, it is the primary exporter.

Still open:
- Dependencies always compiled or behind a cargo feature like
  `console-subscriber`? Always-on with a runtime toggle avoids `cfg` noise at
  every call site; the Prometheus stack adds only `prometheus` 0.14 + `once_cell`
  on top of the SDK crates. A feature keeps builds without observability
  untouched.
- Embedding/GamesTest: own the provider on `Server` (recommended) or use the
  process-global meter provider? Owned avoids the "global meters created before
  `set_meter_provider` stay no-op" trap and allows two servers in one process.
- Should tick-level phase histograms be on by default or a debug-level
  toggle? Cost is negligible, but the series count multiplies by world count.

## What was verified, and what was not

Verified on 2026-12-27, Apple M4, mini #2, Rust stable 1.97:

- crates.io versions and feature lists for all crates in the table above
  (crates.io API).
- A probe crate using the exact recommended HTTP/protobuf features built and
  ran inside `#[tokio::main]`, POSTing protobuf payloads to a local HTTP mock
  (`/v1/metrics`, `application/x-protobuf`, 3 periodic exports plus shutdown
  flush). Also verified `WithExportConfig::with_timeout` exists, and that no
  `protoc` is needed.
- A gRPC/tonic probe (`grpc-tonic`, no TLS features) compiled without
  `protoc`; it was not connected to a live gRPC collector.
- A Prometheus exporter probe served `/metrics` through axum and produced the
  expected text output, including the `_ratio` naming for unit `"1"` and
  `_milliseconds_bucket` for `ms`.
- Adding the HTTP and gRPC dependencies temporarily to
  `crates/pumpkin-core/Cargo.toml` resolved cleanly against the workspace
  `Cargo.lock` with no duplicate major versions; the temporary edits were
  reverted and are not part of this branch.
- Hot-path nanosecond numbers and toy binary sizes from the table above.
- Homelab stack on mini #2: OrbStack 2.3.1 installed with Homebrew, started
  headless with `orbctl start`; Prometheus 3.17.0 and Grafana 13.4.1 healthy in
  Docker on tailscale-only binds; Grafana datasource proxy query to Prometheus
  returned `prometheus` job up=1 and `pumpkin` job up=0 (expected, endpoint not
  built yet); both HTTP endpoints returned 200 from mini #1 over tailscale;
  restart policy verified with a test container that exits non-zero.
- Line references were taken from `upstream/master` at `ecc07101c`. The local
  `master` in this checkout was older; rebase before implementing.

Not verified: OTLP/HTTP against a real collector or Grafana Cloud, the
collector config above, PromQL/dashboards against real Pumpkin series (endpoint
not implemented yet), HTTPS/TLS exporter features (`reqwest-rustls`,
`tls-aws-lc`), OTel logs/traces bridges, sysinfo process metric behaviour on
Linux (probes ran on macOS), boot survival of OrbStack/containers after a
reboot, and the actual binary size or compile-time delta in Pumpkin.
