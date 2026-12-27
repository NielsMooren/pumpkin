use std::sync::Mutex;

use pumpkin_config::PyroscopeConfig;
use pyroscope::backend::{BackendConfig, PprofConfig, pprof_backend};
use pyroscope::pyroscope::{PyroscopeAgent, PyroscopeAgentBuilder, PyroscopeAgentRunning};
use tracing::{info, warn};

/// Keeps the Pyroscope profiling agent alive and stops it cleanly on shutdown.
pub(super) struct Profiler {
    agent: Mutex<Option<PyroscopeAgent<PyroscopeAgentRunning>>>,
}

impl Profiler {
    pub(super) fn start(config: &PyroscopeConfig, instance_id: u64) -> Option<Self> {
        let endpoint = config.endpoint.trim();
        if endpoint.is_empty() {
            warn!("Pyroscope profiling is enabled but its endpoint is empty; profiling disabled");
            return None;
        }

        let sample_rate = config.sample_rate_hz.get();
        let instance_id = format!("{instance_id:016x}");
        let agent = PyroscopeAgentBuilder::new(
            endpoint,
            "pumpkin",
            sample_rate,
            "pyroscope-rs",
            env!("CARGO_PKG_VERSION"),
            pprof_backend(
                PprofConfig { sample_rate },
                BackendConfig {
                    report_thread_name: true,
                    ..BackendConfig::default()
                },
            ),
        )
        .tags(vec![
            ("service_name", "pumpkin"),
            ("service_version", env!("CARGO_PKG_VERSION")),
            ("service_git_ref", crate::GIT_HASH),
            ("service_instance_id", instance_id.as_str()),
        ])
        .build();

        let agent = match agent {
            Ok(agent) => agent,
            Err(err) => {
                warn!("Failed to initialize Pyroscope profiler: {err}");
                return None;
            }
        };
        let running = match agent.start() {
            Ok(running) => running,
            Err(err) => {
                warn!("Failed to start Pyroscope profiler: {err}");
                return None;
            }
        };
        info!(
            "Pyroscope CPU profiling is sending to {endpoint} at {sample_rate} Hz (service=pumpkin, git={}, instance={instance_id})",
            crate::GIT_HASH
        );
        Some(Self {
            agent: Mutex::new(Some(running)),
        })
    }

    pub(super) fn shutdown(&self) {
        let agent = self
            .agent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(agent) = agent {
            match agent.stop() {
                Ok(ready) => ready.shutdown(),
                Err(err) => warn!("Failed to stop Pyroscope profiler: {err}"),
            }
        }
    }
}
