#![cfg_attr(
    not(test),
    deny(
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented,
        clippy::unwrap_used
    )
)]

//! Parse a [`Layout`] from TOML or load one from disk. Call [`Layout::prepare`]
//! once, then [`PreparedBuild::build`] for each set of inputs. Use [`Selection`]
//! to combine several layouts or choose multiple blocks in a specific order.
//!
//! ```
//! use mint_core::{BuildOptions, Layout, data::JsonDataSource};
//!
//! let layout = Layout::parse("flash.toml", r#"
//! [mint]
//! abi = "generic-le"
//! [device.header]
//! start_address = 0x1000
//! length = 2
//! [device.data]
//! limit = { type = "u16", name = "Voltage limit", default = 24 }
//! "#)?;
//! let plan = layout.prepare(None)?;
//! let data = JsonDataSource::from_str(r#"{"User":{"Voltage limit":48}}"#, &["User".into()])?;
//! let image = plan.build(Some(&data), BuildOptions::default())?;
//! assert_eq!(image.ranges[0].bytestream, [48, 0]);
//! let defaults = plan.build(None, BuildOptions::default())?;
//! assert_eq!(defaults.ranges[0].bytestream, [24, 0]);
//! # Ok::<(), mint_core::error::MintError>(())
//! ```
//!
//! [`PreparedBuild::inspect`] exposes the input names, defaults and resolved
//! offsets for a selection. Set [`BuildOptions::capture_values`] to see the
//! [values applied](BuildArtifact::used_values) after conversion. Use
//! [`BuildArtifact::render`] to export the resulting bytes as HEX or S-records.
//!
//! On `wasm32-unknown-unknown`, use [`Layout::parse`] and
//! [`data::JsonDataSource::from_str`] to supply inputs in memory. The optional
//! `excel` feature adds file-backed workbook support for native applications.

mod build;
pub mod data;
pub mod error;
mod fingerprint;
mod header;
pub mod inspect;
mod layout;
mod output;

pub use build::{
    BlockStat, BuildArtifact, BuildOptions, BuildStats, ConversionMode, LayoutStats, PreparedBuild,
};
pub use fingerprint::BlockFingerprint;
pub use layout::selection::{BlockSelector, Selection};
pub use layout::{Layout, abi};
pub use output::{DataRange, OutputFormat};
