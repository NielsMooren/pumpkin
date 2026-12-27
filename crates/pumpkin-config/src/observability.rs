use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZero;

use serde::{Deserialize, Serialize};

/// Configuration for the observability stack (Prometheus metrics and Pyroscope profiling).
#[derive(Deserialize, Serialize, Clone, Debug, toml_spanner::Toml)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct ObservabilityConfig {
    /// Whether the Prometheus metrics endpoint is enabled.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Address the Prometheus metrics endpoint listens on.
    #[toml(default = Self::default().address, with = toml_spanner::helper::parse_string)]
    pub address: SocketAddr,
    /// Continuous CPU profiling with Pyroscope.
    #[toml(default = Self::default().pyroscope)]
    pub pyroscope: PyroscopeConfig,
}

impl Default for ObservabilityConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            address: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 25586),
            pyroscope: PyroscopeConfig::default(),
        }
    }
}

/// Configuration for sending continuous CPU profiles to Pyroscope.
#[derive(Deserialize, Serialize, Clone, Debug, toml_spanner::Toml)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct PyroscopeConfig {
    /// Whether continuous CPU profiling is enabled. Requires observability to be enabled.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// Base URL of the Pyroscope server.
    #[toml(default = Self::default().endpoint)]
    pub endpoint: String,
    /// CPU sampling rate in Hz (samples per second).
    #[toml(default = Self::default().sample_rate_hz, with = crate::toml_adapters::serde_value)]
    pub sample_rate_hz: NonZero<u32>,
}

impl Default for PyroscopeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: "http://127.0.0.1:4040".to_string(),
            sample_rate_hz: NonZero::new(100).unwrap_or(NonZero::<u32>::MIN),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observability_default() {
        let config = ObservabilityConfig::default();
        assert!(!config.enabled);
        assert_eq!(config.address, "127.0.0.1:25586".parse().unwrap());
    }

    #[test]
    fn observability_toml_deserialization() {
        let toml_str = r#"
            enabled = true
            address = "100.68.183.75:25586"
        "#;

        let config: ObservabilityConfig = toml::from_str(toml_str).unwrap();
        assert!(config.enabled);
        assert_eq!(config.address, "100.68.183.75:25586".parse().unwrap());
    }

    #[test]
    fn pyroscope_toml_deserialization() {
        let toml_str = r#"
            [pyroscope]
            enabled = true
            endpoint = "http://100.115.91.6:4040"
            sample_rate_hz = 200
        "#;

        let config: ObservabilityConfig = toml::from_str(toml_str).unwrap();
        assert!(config.pyroscope.enabled);
        assert_eq!(config.pyroscope.endpoint, "http://100.115.91.6:4040");
        assert_eq!(config.pyroscope.sample_rate_hz.get(), 200);
    }
}
