#![doc = include_str!("../README.md")]
#![deny(missing_docs)]

mod bulb;
mod discovery;
mod error;
mod push;
mod stream;
mod transport;

pub mod protocol;

#[cfg(feature = "cli")]
pub mod cli;

#[cfg(any(test, feature = "test-util"))]
pub mod mock;

pub use bulb::{Bulb, PORT};
#[cfg(feature = "auto-broadcast")]
pub use discovery::local_broadcast_targets;
pub use discovery::{
    BROADCAST, DEFAULT_INTERVAL, DEFAULT_WAIT, Discovered, Discovery, DiscoveryStream,
};
pub use error::{Error, Result};
pub use protocol::{
    Adjustable, BulbClass, BulbData, BulbType, Category, Channel, Derivation, DeviceError, Devices,
    Dimming, Features, Heads, Kelvin, KelvinRange, ModelConfig, ModuleName, PULSE_SCENE_ID, Pilot,
    PilotBuilder, PilotParams, Power, PulseDelta, PulseParams, Ratio, Request, Response, Scene,
    SceneId, Speed, Success, SystemConfig, UserConfig,
};
pub use push::{
    PUSH_KEEPALIVE_INTERVAL, PUSH_PORT, PushEvent, PushManager, PushSubscription, PushUnavailable,
};
pub use stream::{BulbStream, DEFAULT_STREAM_INTERVAL, StreamConfig, StreamCounters};
pub use transport::RetryPolicy;
