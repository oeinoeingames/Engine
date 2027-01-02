//! Shared game-facing SDK. Time and input originate at the host boundary.
#![cfg_attr(not(any(feature = "std", all(windows, feature = "host"))), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]
extern crate alloc;

pub use audio;
pub mod actions;
pub mod animation;
#[cfg(feature = "3d")]
pub use scene;
pub mod assets;
pub mod diagnostics;
pub mod display;
pub mod framegraph;
pub mod graphics;
pub mod host;
pub mod jobs;
pub mod level;
pub mod memory;
pub mod menus;
pub mod ogg;
#[cfg(feature = "3d")]
pub mod model_asset;
#[cfg(any(feature = "std", target_os = "none"))]
pub mod net;
#[cfg(feature = "3d")]
pub mod physics;
pub mod progress;
pub mod random;
pub mod runtime;
#[cfg(feature = "3d")]
pub mod spatial;
pub mod storage;
#[cfg(feature = "testing")]
pub mod testing;
pub mod time;
pub mod ui;
pub mod video;
#[cfg(all(feature = "host", target_family = "wasm"))]
mod web;
#[cfg(all(windows, feature = "host"))]
mod windows_gpu;
#[cfg(all(windows, feature = "host"))]
mod windows_quads;
#[cfg(all(windows, feature = "host", feature = "3d"))]
mod windows_world;
pub mod world;

// Keep the public guide snippets in the same compile checks as the SDK.
// They are absent from release code and from generated API documentation.
#[cfg(all(doctest, feature = "std"))]
mod guides {
    #[doc = include_str!("../../../docs/sdk.md")]
    mod sdk {}
    #[doc = include_str!("../../../docs/network.md")]
    mod network {}
    #[doc = include_str!("../../../docs/storage.md")]
    mod storage {}
    #[doc = include_str!("../../../docs/profiling.md")]
    mod profiling {}
    #[cfg(feature = "3d")]
    #[doc = include_str!("../../../docs/models.md")]
    mod models {}
    #[cfg(feature = "3d")]
    #[doc = include_str!("../../../docs/physics.md")]
    mod physics {}
}
