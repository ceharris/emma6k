use super::{
    DeviceModule, DeviceModuleError, InstantiationContext, TransportSpec, TransportSpecFormat,
};
use crate::bus::DeviceIdAllocator;
use crate::device::{Via6522, ViaProtocol};
use crate::{AddressRange, BusConfig, IoDevice, TransportRelay};
use figment::providers::Serialized;
use figment::value::{Dict, Value};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

// Size of the device on the bus (in contiguous bytes of address space)
const BUS_SIZE: u16 = 16;

// Default IRQ to assign to this device
const DEFAULT_IRQ: u32 = 1;

/// 6522 Versatile Interface Adapter module.
#[derive(Clone)]
pub struct Via6522Module;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Via6522Attributes {
    protocol: Option<ViaProtocol>,
    transport: Option<TransportSpecFormat>,
    irq: Option<u32>,
}

impl DeviceModule for Via6522Module {
    fn name(&self) -> &'static str {
        "via/6522"
    }

    async fn instantiate(
        &self,
        bus_config: BusConfig,
        address: u16,
        attributes: &HashMap<String, Value>,
        context: &InstantiationContext,
        id_allocator: Arc<Mutex<DeviceIdAllocator>>,
    ) -> Result<BusConfig, DeviceModuleError> {
        let attrs = Dict::from_iter(attributes.clone());
        let config: Via6522Attributes = figment::Figment::new()
            .merge(Serialized::defaults(attrs))
            .extract()
            .map_err(|e| DeviceModuleError::Config(format!("configuration error: {e}")))?;

        let transport_spec = config
            .transport
            .map(TransportSpec::try_from)
            .transpose()
            .map_err(DeviceModuleError::Config)?;

        let protocol = config.protocol.unwrap_or_default();
        if let Some(spec) = &transport_spec {
            check_transport(protocol, spec)?;
        }

        let irq = config.irq.unwrap_or(DEFAULT_IRQ);
        let device_id = id_allocator
            .lock()
            .unwrap()
            .for_irq(irq)
            .map_err(DeviceModuleError::BusConfig)?;

        let device = {
            let mut dev = Via6522::new(self.name())
                .with_address(address)
                .with_protocol(protocol);
            if let Some(transport_spec) = transport_spec {
                let (transport, relay) = transport_spec
                    .to_transport_with_reporter(
                        context.transport_reporter(dev.identity()),
                        context.pipe_exit_reporter(dev.identity()),
                    )
                    .await
                    .map_err(DeviceModuleError::Transport)?;
                // check_transport has matched the transport kind to the protocol.
                match relay {
                    TransportRelay::Tagged(relay) => dev.attach_transport(transport, relay),
                    TransportRelay::Byte(relay) => {
                        dev.attach_exclusive_transport(transport, relay);
                        if let Some(sender) = &context.error_sender {
                            dev.set_error_sender(sender.clone());
                        }
                    }
                }
            }
            if let Some(sender) = &context.log_sender {
                dev.set_log_sender(sender.clone());
            }
            dev
        };

        bus_config
            .device(
                AddressRange::new(address, address + (BUS_SIZE - 1)),
                device_id,
                Box::new(device),
            )
            .map_err(DeviceModuleError::BusConfig)
    }
}

/// Checks that `spec` suits `protocol`, before the transport is built, so that a rejected
/// configuration opens no pty and spawns no child.
fn check_transport(protocol: ViaProtocol, spec: &TransportSpec) -> Result<(), DeviceModuleError> {
    let point_to_point = matches!(spec, TransportSpec::Pty { .. } | TransportSpec::Pipe { .. });
    match protocol {
        ViaProtocol::Exclusive if !matches!(spec, TransportSpec::Pipe { .. }) => {
            Err(DeviceModuleError::Config(
                "via/6522 protocol `exclusive` requires a `pipe:` transport".to_string(),
            ))
        }
        ViaProtocol::Ascii | ViaProtocol::Binary if point_to_point => {
            Err(DeviceModuleError::Config(
                "via/6522 requires a multipoint transport (tcp/unix); \
                 point-to-point transports (pty/pipe) don't support per-client tagging; \
                 use protocol `exclusive` for a single peer on a `pipe:` transport"
                    .to_string(),
            ))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attributes(protocol: Option<&str>, transport: &str) -> HashMap<String, Value> {
        let mut attributes = HashMap::new();
        if let Some(protocol) = protocol {
            attributes.insert("protocol".to_string(), Value::from(protocol));
        }
        attributes.insert("transport".to_string(), Value::from(transport));
        attributes
    }

    async fn instantiate(
        attributes: HashMap<String, Value>,
    ) -> Result<BusConfig, DeviceModuleError> {
        Via6522Module
            .instantiate(
                BusConfig::new(),
                0xC000,
                &attributes,
                &InstantiationContext::default(),
                Arc::new(Mutex::new(DeviceIdAllocator::new())),
            )
            .await
    }

    fn config_error(result: Result<BusConfig, DeviceModuleError>) -> String {
        match result {
            Err(DeviceModuleError::Config(message)) => message,
            Err(other) => panic!("expected DeviceModuleError::Config, got {other}"),
            Ok(_) => panic!("expected DeviceModuleError::Config, got Ok"),
        }
    }

    #[tokio::test]
    async fn exclusive_with_pipe_is_accepted() {
        let result = instantiate(attributes(Some("exclusive"), "pipe:/bin/cat")).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn exclusive_protocol_name_is_case_insensitive() {
        let result = instantiate(attributes(Some("Exclusive"), "pipe:/bin/cat")).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn exclusive_without_pipe_is_rejected() {
        for transport in ["tcp:0", "unix:/nonexistent-dir/via.sock", "pty"] {
            let message = config_error(instantiate(attributes(Some("exclusive"), transport)).await);
            assert!(
                message.contains("`exclusive` requires a `pipe:` transport"),
                "{transport}: {message}"
            );
        }
    }

    #[tokio::test]
    async fn multipoint_protocols_with_point_to_point_transports_are_rejected() {
        for protocol in [None, Some("ascii"), Some("binary")] {
            for transport in ["pipe:/bin/cat", "pty"] {
                let message = config_error(instantiate(attributes(protocol, transport)).await);
                assert!(
                    message.contains("requires a multipoint transport"),
                    "{protocol:?} {transport}: {message}"
                );
            }
        }
    }

    #[tokio::test]
    async fn rejected_pipe_spawns_no_child() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("spawned");
        let transport = format!("pipe:/usr/bin/touch,{}", marker.display());
        config_error(instantiate(attributes(Some("binary"), &transport)).await);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!marker.exists(), "the pipe's child was spawned");
    }

    #[tokio::test]
    async fn bad_protocol_name_lists_every_protocol() {
        let message =
            config_error(instantiate(attributes(Some("lockstep"), "pipe:/bin/cat")).await);
        for name in ["'ascii'", "'binary'", "'exclusive'"] {
            assert!(message.contains(name), "{name} missing from: {message}");
        }
    }
}
