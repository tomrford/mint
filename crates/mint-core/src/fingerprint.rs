use crate::layout::{
    Layout,
    error::LayoutError,
    selection::{calculate_fingerprints, select_blocks},
};

/// A block's deterministic 64-bit ABI fingerprint.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct BlockFingerprint {
    pub block: String,
    /// Numeric fingerprint written to fingerprint fields.
    pub value: u64,
}

impl BlockFingerprint {
    /// Return the fingerprint as exactly 16 lowercase hexadecimal characters.
    pub fn hex(&self) -> String {
        format!("{:016x}", self.value)
    }
}

impl Layout {
    /// Calculate one or all block fingerprints in declaration order.
    /// Pass `None` for all blocks. Empty layouts return [`LayoutError::NoBlocksProvided`].
    /// Fingerprints describe storage shape and exclude input names and defaults.
    pub fn fingerprints(&self, block: Option<&str>) -> Result<Vec<BlockFingerprint>, LayoutError> {
        let roots = select_blocks(self, block)?;
        if roots.is_empty() {
            return Err(LayoutError::NoBlocksProvided);
        }
        let fingerprints = calculate_fingerprints(
            self,
            roots.iter().map(|(name, block)| (name.as_str(), block)),
        )?;
        Ok(fingerprints
            .into_iter()
            .map(|(block, value)| BlockFingerprint {
                block: block.to_owned(),
                value,
            })
            .collect())
    }
}
