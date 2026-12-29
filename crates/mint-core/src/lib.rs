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
//! when the image spans multiple layouts or a subset of blocks.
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
//! # Ok::<(), mint_core::error::MintError>(())
//! ```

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
