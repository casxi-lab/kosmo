//! The server configuration of the `kosmo-server-host` program.

use kosmo_server::ServerLoopConfig;
use kosmo_types::Epoch;

/// The configuration with which `kosmo-server-host` serves its clients:
/// version 2 of `Session` with the interfaces that come with it, on an output of
/// `width` by `height` pixels. A client that knows only version 1 is served in version 1.
pub fn server_loop_config(epoch: Epoch, width: u32, height: u32) -> ServerLoopConfig {
    let mut config = ServerLoopConfig::default().with_protocol_v2();
    config.base_config.epoch = epoch;
    config.base_config.output_width = width;
    config.base_config.output_height = height;
    config
}
