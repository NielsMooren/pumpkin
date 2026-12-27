use std::net::{Ipv4Addr, SocketAddr};

use serde::{Deserialize, Serialize};

/// Configuration for the Prometheus metrics endpoint.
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
}

impl Default for ObservabilityConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            address: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 25586),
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
}
