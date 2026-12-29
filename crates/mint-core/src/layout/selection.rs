use super::block::{Block, Layout};
use super::error::LayoutError;
use super::fingerprint::fingerprint;
use super::resolved::{PlannedBlock, ResolvedLayout, StagedBlock};
use crate::{PreparedBuild, error::MintError};
use indexmap::IndexMap;
use indexmap::map::Slice;
use rayon::prelude::*;
use std::collections::{HashMap, hash_map::Entry};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
pub(crate) enum Operation {
    Build,
    Header,
}

impl Operation {
    pub(crate) fn error(self, path: &Path, block: &str, error: impl Into<MintError>) -> MintError {
        let block_name = block.to_owned();
        let layout_file = path.display().to_string();
        let source = Box::new(error.into());
        match self {
            Self::Build => MintError::InBlock {
                block_name,
                layout_file,
                source,
            },
            Self::Header => MintError::InHeaderBlock {
                block_name,
                layout_file,
                source,
            },
        }
    }
}

/// Select one block or all blocks by layout name. File selections use the name as a path.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct BlockSelector {
    pub layout: PathBuf,
    pub block: Option<String>,
}

impl BlockSelector {
    pub fn all(layout: impl Into<PathBuf>) -> Self {
        Self {
            layout: layout.into(),
            block: None,
        }
    }

    pub fn named(layout: impl Into<PathBuf>, block: impl AsRef<str>) -> Self {
        Self {
            layout: layout.into(),
            block: Some(block.as_ref().to_owned()),
        }
    }
}

#[derive(Debug)]
enum Layouts<'a> {
    Files(Vec<Layout>),
    Parsed(&'a [Layout]),
}

/// An ordered selection of blocks from one or more layouts. The first
/// occurrence of each block determines its position in the output.
#[derive(Debug)]
pub struct Selection<'a> {
    layouts: Layouts<'a>,
    selectors: Vec<(usize, Option<String>)>,
}

impl Selection<'static> {
    /// Read each distinct file once. Equivalent paths share the first supplied name.
    pub fn load(selectors: &[BlockSelector]) -> Result<Self, LayoutError> {
        let mut paths = HashMap::new();
        let mut files = IndexMap::new();
        let selectors = selectors
            .iter()
            .map(|selector| {
                let index = match paths.entry(selector.layout.as_os_str()) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        let canonical = selector.layout.canonicalize().map_err(|error| {
                            LayoutError::FileError(format!(
                                "failed to resolve layout file '{}': {error}",
                                selector.layout.display()
                            ))
                        })?;
                        let file = files.entry(canonical);
                        let index = file.index();
                        file.or_insert(&selector.layout);
                        *entry.insert(index)
                    }
                };
                Ok((index, selector.block.clone()))
            })
            .collect::<Result<_, LayoutError>>()?;
        let paths = files.into_values().collect::<Vec<_>>();
        let layouts = paths
            .into_par_iter()
            .map(Layout::load)
            .collect::<Result<_, _>>()?;
        Ok(Self {
            layouts: Layouts::Files(layouts),
            selectors,
        })
    }
}

impl<'a> Selection<'a> {
    /// Borrow layouts with unique names. Selectors match those names without
    /// resolving filesystem paths. The same layouts can back other selections.
    pub fn from_layouts(
        layouts: &'a [Layout],
        selectors: &[BlockSelector],
    ) -> Result<Self, LayoutError> {
        let mut indexed = HashMap::new();
        for (index, layout) in layouts.iter().enumerate() {
            if indexed.insert(&layout.name, index).is_some() {
                return Err(LayoutError::FileError(format!(
                    "duplicate layout name '{}'",
                    layout.name.display()
                )));
            }
        }
        let selectors = selectors
            .iter()
            .map(|selector| {
                let &index = indexed.get(&selector.layout).ok_or_else(|| {
                    let mut available = indexed
                        .keys()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>();
                    available.sort_unstable();
                    LayoutError::BlockNotFound(format!(
                        "layout '{}'. Available layouts: {}",
                        selector.layout.display(),
                        available.join(", ")
                    ))
                })?;
                Ok((index, selector.block.clone()))
            })
            .collect::<Result<_, LayoutError>>()?;
        Ok(Self {
            layouts: Layouts::Parsed(layouts),
            selectors,
        })
    }

    fn resolve(&self, operation: Operation) -> Result<PreparedSelection<'_>, MintError> {
        PreparedSelection::new(
            operation,
            match &self.layouts {
                Layouts::Files(files) => files,
                Layouts::Parsed(layouts) => layouts,
            },
            self.selectors.iter().map(|(i, b)| (*i, b.as_deref())),
        )
    }

    /// Validate all selected allocations before loading any data.
    pub fn prepare(&self) -> Result<PreparedBuild<'_>, MintError> {
        PreparedBuild::from_selection(self.resolve(Operation::Build)?)
    }

    /// Generate a combined header, even when blocks share address ranges.
    pub fn header(&self) -> Result<String, MintError> {
        crate::header::generate_prepared(&self.resolve(Operation::Header)?)
    }
}

impl Layout {
    fn resolve(
        &self,
        operation: Operation,
        block: Option<&str>,
    ) -> Result<PreparedSelection<'_>, MintError> {
        PreparedSelection::new(operation, std::slice::from_ref(self), [(0, block)])
    }

    /// Prepare one block or, with `None`, all blocks in declaration order.
    /// Checks allocations before any input data is needed.
    pub fn prepare(&self, block: Option<&str>) -> Result<PreparedBuild<'_>, MintError> {
        PreparedBuild::from_selection(self.resolve(Operation::Build, block)?)
    }

    /// Generate a C11 header for one or all blocks without checking for overlapping allocations.
    pub fn header(&self, block: Option<&str>) -> Result<String, MintError> {
        crate::header::generate_prepared(&self.resolve(Operation::Header, block)?)
    }
}

pub(crate) struct PreparedSelection<'a> {
    groups: Vec<PlannedLayout<'a>>,
    order: Vec<(usize, usize)>,
}

impl<'a> PreparedSelection<'a> {
    fn new<'s>(
        operation: Operation,
        layouts: &'a [Layout],
        selectors: impl IntoIterator<Item = (usize, Option<&'s str>)>,
    ) -> Result<Self, MintError> {
        let mut roots = vec![IndexMap::new(); layouts.len()];
        let mut order = Vec::new();
        for (index, name) in selectors {
            let layout = &layouts[index];
            for (name, block) in select_blocks(layout, name)? {
                let (block_index, previous) = roots[index].insert_full(name.as_str(), block);
                if previous.is_none() {
                    order.push((index, block_index));
                }
            }
        }
        if order.is_empty() {
            return Err(LayoutError::NoBlocksProvided.into());
        }
        let groups = layouts
            .par_iter()
            .zip(roots)
            .map(|(layout, roots)| {
                plan_layout(layout, roots).map_err(|error| match error {
                    LayoutError::InBlock { block, source } => {
                        operation.error(layout.name(), &block, *source)
                    }
                    error => error.into(),
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { groups, order })
    }
}

pub(crate) struct SelectedBlock<'a> {
    pub(crate) name: &'a str,
    pub(crate) path: &'a Path,
    pub(crate) plan: &'a PlannedBlock<'a>,
    pub(crate) layout: &'a PlannedLayout<'a>,
}

impl PreparedSelection<'_> {
    pub(crate) fn blocks(&self) -> impl ExactSizeIterator<Item = SelectedBlock<'_>> {
        self.order.iter().map(|&key| self.selected(key))
    }

    pub(crate) fn par_blocks(&self) -> impl IndexedParallelIterator<Item = SelectedBlock<'_>> {
        self.order.par_iter().map(|&key| self.selected(key))
    }

    fn selected(&self, (index, block_index): (usize, usize)) -> SelectedBlock<'_> {
        let layout = &self.groups[index];
        let Some((&name, plan)) = layout.blocks.get_index(block_index) else {
            unreachable!("preparation preserves the selected indices");
        };
        SelectedBlock {
            name,
            path: layout.config.name(),
            plan,
            layout,
        }
    }
}

pub(crate) fn select_blocks<'a>(
    layout: &'a Layout,
    name: Option<&str>,
) -> Result<&'a Slice<String, Block>, LayoutError> {
    let Some(name) = name else {
        return Ok(layout.blocks.as_slice());
    };
    let index = layout.blocks.get_index_of(name).ok_or_else(|| {
        LayoutError::BlockNotFound(format!(
            "'{name}' in '{}'. Available blocks: {}",
            layout.name.display(),
            block_names(layout)
        ))
    })?;
    Ok(&layout.blocks[index..=index])
}

pub(crate) struct PlannedLayout<'a> {
    pub(crate) config: &'a Layout,
    pub(crate) blocks: IndexMap<&'a str, PlannedBlock<'a>>,
}

struct StagedLayout<'a> {
    config: &'a Layout,
    blocks: IndexMap<&'a str, StagedBlock<'a>>,
    fingerprints: IndexMap<&'a str, u64>,
}

/// Validate selected blocks and compute the fingerprints required by `roots`.
fn stage_layout<'a>(
    config: &'a Layout,
    roots: impl IntoIterator<Item = (&'a str, &'a Block)>,
    hash_roots: bool,
) -> Result<StagedLayout<'a>, LayoutError> {
    let mut resolved_blocks = HashMap::new();
    let mut blocks = IndexMap::new();
    let mut required = IndexMap::new();

    for (name, block) in roots {
        let resolved = ResolvedLayout::new(&block.data, config.mint.abi)
            .map_err(|source| in_block(name, source))?;
        let staged = resolved
            .stage(name, block, config)
            .map_err(|source| in_block(name, source))?;
        if hash_roots {
            required.insert(name, block);
        }
        for &target in staged.fingerprint_targets() {
            let entry = required.entry(target);
            if let indexmap::map::Entry::Vacant(entry) = entry {
                entry.insert(config.blocks.get(target).ok_or_else(|| {
                    in_block(
                        name,
                        LayoutError::BlockNotFound(format!(
                            "fingerprint target '{target}' from block '{name}'. Available blocks: {}",
                            block_names(config)
                        )),
                    )
                })?);
            }
        }
        resolved_blocks.insert(name, resolved);
        blocks.insert(name, staged);
    }

    let fingerprints = required
        .into_iter()
        .map(|(name, block)| {
            let digest = match resolved_blocks.get(name) {
                Some(resolved) => fingerprint(resolved),
                None => ResolvedLayout::new(&block.data, config.mint.abi)
                    .and_then(|resolved| fingerprint(&resolved)),
            };
            digest
                .map(|value| (name, value))
                .map_err(|source| in_block(name, source))
        })
        .collect::<Result<_, _>>()?;

    Ok(StagedLayout {
        config,
        blocks,
        fingerprints,
    })
}

/// Validate selected blocks and bind every resolved fingerprint into their IR.
pub(crate) fn plan_layout<'a>(
    config: &'a Layout,
    roots: impl IntoIterator<Item = (&'a str, &'a Block)>,
) -> Result<PlannedLayout<'a>, LayoutError> {
    let staged = stage_layout(config, roots, false)?;
    let blocks = staged
        .blocks
        .into_iter()
        .map(|(name, block)| {
            block
                .bind_fingerprints(&staged.fingerprints)
                .map(|planned| (name, planned))
                .map_err(|source| in_block(name, source))
        })
        .collect::<Result<_, _>>()?;
    Ok(PlannedLayout {
        config: staged.config,
        blocks,
    })
}

/// Validate selected blocks and return their own ABI fingerprints in input order.
pub(crate) fn calculate_fingerprints<'a>(
    config: &'a Layout,
    roots: impl IntoIterator<Item = (&'a str, &'a Block)>,
) -> Result<Vec<(&'a str, u64)>, LayoutError> {
    let staged = stage_layout(config, roots, true)?;
    staged
        .blocks
        .keys()
        .map(|&name| {
            let value = staged.fingerprints.get(name).copied().ok_or_else(|| {
                in_block(
                    name,
                    LayoutError::InvalidLayout(format!(
                        "fingerprint for block '{name}' was not computed"
                    )),
                )
            })?;
            Ok((name, value))
        })
        .collect()
}

fn block_names(config: &Layout) -> String {
    config.block_names().collect::<Vec<_>>().join(", ")
}

fn in_block(block: &str, source: LayoutError) -> LayoutError {
    LayoutError::InBlock {
        block: block.to_owned(),
        source: Box::new(source),
    }
}
