//! Night Relay. The exact same note chart and judge run in every host.
#![cfg_attr(not(feature = "std"), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]
extern crate alloc;

mod chart;
mod music;
mod simulation;
pub use chart::*;
pub use music::spatial_params;
pub use simulation::*;
mod art;
mod content;
mod session;
mod view;
pub use content::Content;
pub use session::Session;
#[cfg(target_os = "none")]
mod switch;

mod stream;
pub use stream::{StreamedProject, PCM_BLOCK_BYTES};

#[cfg(feature = "std")]
pub use art::application_icon;
