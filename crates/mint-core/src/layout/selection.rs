use super::block::{Block, Config};
use super::error::LayoutError;
use super::fingerprint::fingerprint;
use super::resolved::{PlannedBlock, ResolvedLayout, StagedBlock};
use indexmap::IndexMap;
use indexmap::map::Slice;
use rayon::prelude::*;
use std::collections::{HashMap, hash_map::Entry};
use std::path::{Path, PathBuf};

pub(crate) enum SelectionError {
    Layout(LayoutError),
    InBlock {
        block: String,
        layout_file: String,
        source: Box<LayoutError>,
    },
}

impl From<LayoutError> for SelectionError {
    fn from(error: LayoutError) -> Self {
        Self::Layout(error)
    }
}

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

    pub fn display_name(&self) -> String {
        match &self.block {
            Some(block) => format!("{}#{}", self.layout.display(), block),
            None => self.layout.display().to_string(),
        }
    }
}

#[derive(Debug)]
pub struct NamedLayout {
    pub name: PathBuf,
    pub config: Config,
}

pub(crate) struct FileSelection<'a> {
    layouts: Vec<NamedLayout>,
    selectors: Vec<(usize, Option<&'a str>)>,
}

impl<'a> FileSelection<'a> {
    pub(crate) fn load(selectors: &'a [BlockSelector]) -> Result<Self, LayoutError> {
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
                Ok((index, selector.block.as_deref()))
            })
            .collect::<Result<_, LayoutError>>()?;
        let paths = files.into_values().collect::<Vec<_>>();
        let layouts = paths
            .into_par_iter()
            .map(|path| {
                super::load_layout(path).map(|config| NamedLayout {
                    name: path.clone(),
                    config,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { layouts, selectors })
    }

    pub(crate) fn prepare(&self) -> Result<PreparedSelection<'_>, SelectionError> {
        PreparedSelection::new(&self.layouts, &self.selectors)
    }
}

pub(crate) struct PreparedSelection<'a> {
    groups: Vec<(&'a Path, PlannedLayout<'a>)>,
    order: Vec<(usize, usize)>,
}

impl<'a> PreparedSelection<'a> {
    pub(crate) fn named(
        layouts: &'a [NamedLayout],
        selectors: &[BlockSelector],
    ) -> Result<Self, SelectionError> {
        let mut indexed = HashMap::new();
        for (index, layout) in layouts.iter().enumerate() {
            if indexed.insert(&layout.name, index).is_some() {
                return Err(LayoutError::FileError(format!(
                    "duplicate layout name '{}'",
                    layout.name.display()
                ))
                .into());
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
                Ok((index, selector.block.as_deref()))
            })
            .collect::<Result<Vec<_>, LayoutError>>()?;
        Self::new(layouts, &selectors)
    }

    fn new(
        layouts: &'a [NamedLayout],
        selectors: &[(usize, Option<&str>)],
    ) -> Result<Self, SelectionError> {
        let mut roots = vec![IndexMap::new(); layouts.len()];
        let mut order = Vec::new();
        for &(index, name) in selectors {
            let layout = &layouts[index];
            for (name, block) in select_blocks(&layout.config, name, Some(&layout.name))? {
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
                let path = &layout.name;
                plan_layout(&layout.config, roots)
                    .map(|plan| (path.as_path(), plan))
                    .map_err(|error| match error {
                        LayoutError::InBlock { block, source } => SelectionError::InBlock {
                            block,
                            layout_file: path.display().to_string(),
                            source,
                        },
                        error => SelectionError::Layout(error),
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
        let (path, layout) = &self.groups[index];
        let Some((&name, plan)) = layout.blocks.get_index(block_index) else {
            unreachable!("preparation preserves the selected indices");
        };
        SelectedBlock {
            name,
            path,
            plan,
            layout,
        }
    }
}

pub(crate) fn select_block<'a>(
    config: &'a Config,
    name: &str,
    path: Option<&Path>,
) -> Result<(&'a str, &'a Block), LayoutError> {
    config
        .blocks
        .get_key_value(name)
        .map(|(key, block)| (key.as_str(), block))
        .ok_or_else(|| block_not_found(config, name, path))
}

pub(crate) fn select_blocks<'a>(
    config: &'a Config,
    name: Option<&str>,
    path: Option<&Path>,
) -> Result<&'a Slice<String, Block>, LayoutError> {
    let Some(name) = name else {
        return Ok(config.blocks.as_slice());
    };
    let index = config
        .blocks
        .get_index_of(name)
        .ok_or_else(|| block_not_found(config, name, path))?;
    Ok(&config.blocks[index..=index])
}

fn block_not_found(config: &Config, name: &str, path: Option<&Path>) -> LayoutError {
    let origin = path
        .map(|path| format!(" in '{}'", path.display()))
        .unwrap_or_default();
    LayoutError::BlockNotFound(format!(
        "'{name}'{origin}. Available blocks: {}",
        block_names(config)
    ))
}

pub(crate) struct PlannedLayout<'a> {
    pub(crate) config: &'a Config,
    pub(crate) blocks: IndexMap<&'a str, PlannedBlock<'a>>,
}

struct StagedLayout<'a> {
    config: &'a Config,
    blocks: IndexMap<&'a str, StagedBlock<'a>>,
    fingerprints: IndexMap<&'a str, u64>,
}

/// Validate selected blocks and compute the fingerprints required by `roots`.
fn stage_layout<'a>(
    config: &'a Config,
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
    config: &'a Config,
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
    config: &'a Config,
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

fn block_names(config: &Config) -> String {
    config
        .blocks
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

fn in_block(block: &str, source: LayoutError) -> LayoutError {
    LayoutError::InBlock {
        block: block.to_owned(),
        source: Box::new(source),
    }
}
