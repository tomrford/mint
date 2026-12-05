use super::MAX_RESOLVED_BLOCK_SIZE;
use super::abi::{Abi, ScalarAbi, checked_octet_range};
use super::block::{Block, Config, Entry};
pub(crate) use super::entry::LeafDimensions;
use super::entry::{
    BitmapField, EntrySource, FingerprintTarget, RefTarget, RefWidth, ValidatedRef,
};
use super::error::{LayoutError, in_field_path};
use super::scalar_type::{IntWidth, ScalarType};
use super::settings::ChecksumConfig;
use super::value::{DataValue, ValueSource};
use indexmap::IndexMap;
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ResolvedCoordinates {
    pub(crate) offset: usize,
    pub(crate) size: usize,
    pub(crate) alignment: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TargetKind {
    Branch,
    Leaf,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ResolvedPathRef<'a> {
    pub(crate) path: &'a str,
    pub(crate) kind: TargetKind,
    pub(crate) offset_units: u64,
    pub(crate) size: usize,
    pub(crate) alignment: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum ResolvedRefTarget<'a> {
    Path(ResolvedPathRef<'a>),
    Address(u64),
}

pub(crate) struct LayoutBranch<'a, K> {
    pub(crate) coordinates: ResolvedCoordinates,
    pub(crate) children: Vec<(&'a str, LayoutNode<'a, K>)>,
}

pub(crate) enum LayoutNode<'a, K> {
    Branch(LayoutBranch<'a, K>),
    Leaf(LayoutLeaf<K>),
}

pub(crate) struct LayoutLeaf<K> {
    pub(crate) coordinates: ResolvedCoordinates,
    pub(crate) scalar_abi: ScalarAbi,
    pub(crate) scalar_type: ScalarType,
    pub(crate) dimensions: LeafDimensions,
    pub(crate) kind: K,
}

impl<'a, K> LayoutBranch<'a, K> {
    fn try_map_leaves<U>(
        self,
        path: &mut Vec<&'a str>,
        map: &mut impl FnMut(&[&str], K) -> Result<U, LayoutError>,
    ) -> Result<LayoutBranch<'a, U>, LayoutError> {
        let mut children = Vec::with_capacity(self.children.len());
        for (name, child) in self.children {
            path.push(name);
            let node = match child {
                LayoutNode::Branch(sub) => LayoutNode::Branch(sub.try_map_leaves(path, map)?),
                LayoutNode::Leaf(leaf) => LayoutNode::Leaf(LayoutLeaf {
                    coordinates: leaf.coordinates,
                    scalar_abi: leaf.scalar_abi,
                    scalar_type: leaf.scalar_type,
                    dimensions: leaf.dimensions,
                    kind: map(path, leaf.kind)?,
                }),
            };
            path.pop();
            children.push((name, node));
        }
        Ok(LayoutBranch {
            coordinates: self.coordinates,
            children,
        })
    }

    fn try_map_leaves_ref<U>(
        &self,
        path: &mut Vec<&'a str>,
        map: &mut impl FnMut(&[&str], &LayoutLeaf<K>) -> Result<U, LayoutError>,
    ) -> Result<LayoutBranch<'a, U>, LayoutError> {
        let mut children = Vec::with_capacity(self.children.len());
        for &(name, ref child) in &self.children {
            path.push(name);
            let node = match child {
                LayoutNode::Branch(sub) => LayoutNode::Branch(sub.try_map_leaves_ref(path, map)?),
                LayoutNode::Leaf(leaf) => LayoutNode::Leaf(LayoutLeaf {
                    coordinates: leaf.coordinates,
                    scalar_abi: leaf.scalar_abi,
                    scalar_type: leaf.scalar_type,
                    dimensions: leaf.dimensions,
                    kind: map(path, leaf)?,
                }),
            };
            path.pop();
            children.push((name, node));
        }
        Ok(LayoutBranch {
            coordinates: self.coordinates,
            children,
        })
    }
}

impl<K> LayoutNode<'_, K> {
    pub(crate) fn coordinates(&self) -> ResolvedCoordinates {
        match self {
            Self::Branch(branch) => branch.coordinates,
            Self::Leaf(leaf) => leaf.coordinates,
        }
    }

    fn target(&self) -> ResolvedTarget {
        ResolvedTarget {
            coordinates: self.coordinates(),
            kind: match self {
                Self::Branch(_) => TargetKind::Branch,
                Self::Leaf(_) => TargetKind::Leaf,
            },
        }
    }
}

pub(crate) type ResolvedBranch<'a> = LayoutBranch<'a, ResolvedLeafKind<'a>>;
pub(crate) type ResolvedNode<'a> = LayoutNode<'a, ResolvedLeafKind<'a>>;

pub(crate) type PlannedBranch<'a> = LayoutBranch<'a, BoundLeafKind<'a, u64>>;
pub(crate) type PlannedLeaf<'a> = LayoutLeaf<BoundLeafKind<'a, u64>>;

pub(crate) struct ResolvedLayout<'a> {
    pub(crate) root: ResolvedBranch<'a>,
    abi: Abi,
}

pub(crate) enum ResolvedLeafKind<'a> {
    Name(&'a str),
    Value(&'a ValueSource),
    Const(&'a str),
    Bitmap {
        width: IntWidth,
        signed: bool,
        fields: &'a [BitmapField],
    },
    Ref {
        width: RefWidth,
        target: ResolvedRefTarget<'a>,
    },
    RefList {
        width: RefWidth,
        capacity: usize,
        targets: Vec<ResolvedRefTarget<'a>>,
    },
    Checksum(&'a str),
    Fingerprint(&'a FingerprintTarget),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StringWidth {
    U8,
    U16,
}

impl StringWidth {
    pub(crate) fn from_scalar(scalar_type: ScalarType) -> Option<Self> {
        match scalar_type {
            ScalarType::U8 => Some(Self::U8),
            ScalarType::U16 => Some(Self::U16),
            _ => None,
        }
    }
}

pub(crate) enum ValidatedLiteral<'a> {
    Scalar(Cow<'a, DataValue>),
    Array(Cow<'a, [DataValue]>),
    String {
        text: Cow<'a, str>,
        width: StringWidth,
    },
}

pub(crate) enum BoundLeafKind<'a, F = u64> {
    DataSource(&'a str),
    Bitmap {
        width: IntWidth,
        signed: bool,
        fields: &'a [BitmapField],
    },
    Literal(ValidatedLiteral<'a>),
    Ref {
        width: RefWidth,
        address: u64,
    },
    RefList {
        width: RefWidth,
        capacity: usize,
        addresses: Vec<u64>,
    },
    Checksum(&'a ChecksumConfig),
    Fingerprint(F),
}

pub(crate) struct StagedBlock<'a> {
    block: &'a Block,
    abi: Abi,
    allocation: Range<u64>,
    root: LayoutBranch<'a, BoundLeafKind<'a, &'a str>>,
    fingerprint_targets: Vec<&'a str>,
}

impl<'a> StagedBlock<'a> {
    pub(crate) fn fingerprint_targets(&self) -> &[&'a str] {
        &self.fingerprint_targets
    }

    pub(crate) fn bind_fingerprints(
        self,
        fingerprints: &IndexMap<&'a str, u64>,
    ) -> Result<PlannedBlock<'a>, LayoutError> {
        let root = self.root.try_map_leaves(&mut Vec::new(), &mut |_, kind| {
            bind_leaf_fingerprint(kind, fingerprints)
        })?;
        Ok(PlannedBlock {
            block: self.block,
            abi: self.abi,
            allocation: self.allocation,
            root,
        })
    }
}

pub(crate) struct PlannedBlock<'a> {
    pub(crate) block: &'a Block,
    pub(crate) abi: Abi,
    pub(crate) allocation: Range<u64>,
    pub(crate) root: PlannedBranch<'a>,
}

impl PlannedBlock<'_> {
    pub(crate) fn total_size(&self) -> usize {
        self.root.coordinates.size
    }
}

impl<'a> ResolvedLayout<'a> {
    pub(crate) fn new(entry: &'a Entry, abi: Abi) -> Result<Self, LayoutError> {
        let Entry::Branch(entries) = entry else {
            return Err(LayoutError::InvalidLayout(
                "block data must be a table of fields; move the leaf under a field name, such as `value = { type = \"u8\", ... }`".to_owned(),
            ));
        };
        let (mut root, facts) = collect_branch(entries, abi, &mut Vec::new())?;
        let mut cursor = 0usize;
        layout_branch(&mut root, &mut cursor)?;

        if cursor > MAX_RESOLVED_BLOCK_SIZE {
            return Err(LayoutError::InvalidLayout(format!(
                "resolved layout size ({cursor} octets) exceeds Mint's materialized block limit ({MAX_RESOLVED_BLOCK_SIZE} octets)"
            )));
        }

        let mut nodes = HashMap::new();
        if facts.has_path_refs {
            index_branch_targets(&root, &mut Vec::new(), &mut nodes);
        }
        let root = root.try_map_leaves(&mut Vec::new(), &mut |path, kind| {
            resolve_leaf_refs(kind, abi, &nodes).map_err(|error| in_field_path(path, error))
        })?;

        Ok(Self { root, abi })
    }

    pub(crate) fn total_size(&self) -> usize {
        self.root.coordinates.size
    }

    pub(crate) fn abi(&self) -> Abi {
        self.abi
    }

    pub(crate) fn stage(
        &self,
        name: &'a str,
        block: &'a Block,
        config: &'a Config,
    ) -> Result<StagedBlock<'a>, LayoutError> {
        let settings = &config.mint;
        let total_size = self.total_size();
        if total_size > block.header.length as usize {
            return Err(LayoutError::InvalidLayout(format!(
                "resolved layout size ({total_size} octets) exceeds configured block length ({} octets)",
                block.header.length
            )));
        }

        let unit_octets = settings.abi.address_unit_octets();
        if !(block.header.length as usize).is_multiple_of(unit_octets) {
            return Err(LayoutError::InvalidLayout(format!(
                "configured block length ({} octets) is not divisible by the {}-octet addressable unit of ABI '{}'",
                block.header.length,
                unit_octets,
                settings.abi.name()
            )));
        }
        if !total_size.is_multiple_of(unit_octets) {
            return Err(LayoutError::InvalidLayout(format!(
                "resolved layout size ({total_size} octets) is not divisible by the {}-octet addressable unit of ABI '{}'",
                unit_octets,
                settings.abi.name()
            )));
        }

        let allocation = checked_octet_range(
            block.header.start_address,
            u64::from(block.header.length),
            unit_octets,
        )
        .map_err(LayoutError::InvalidLayout)?;

        let mut fingerprint_targets = Vec::new();
        let root = self
            .root
            .try_map_leaves_ref(&mut Vec::new(), &mut |path, leaf| {
                let kind = stage_leaf(leaf, name, block.header.start_address, config, path)
                    .map_err(|error| in_field_path(path, error))?;
                if let BoundLeafKind::Fingerprint(target) = kind {
                    fingerprint_targets.push(target);
                }
                Ok(kind)
            })?;
        Ok(StagedBlock {
            block,
            abi: self.abi,
            allocation,
            root,
            fingerprint_targets,
        })
    }
}

pub(crate) fn check_1d_length(length: usize, size: usize, strict: bool) -> Result<(), LayoutError> {
    if length > size {
        return Err(LayoutError::DataValueExportFailed(
            "Array/string is larger than defined size.".to_owned(),
        ));
    }
    if strict && length < size {
        return Err(LayoutError::DataValueExportFailed(
            "Array/string is smaller than defined size (strict SIZE).".to_owned(),
        ));
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct ResolvedTarget {
    coordinates: ResolvedCoordinates,
    kind: TargetKind,
}

#[derive(Clone, Copy)]
struct CollectFacts {
    larger_than_one_octet: bool,
    has_path_refs: bool,
}

enum CollectedLeafKind<'a> {
    Name(&'a str),
    Value(&'a ValueSource),
    Const(&'a str),
    Bitmap {
        width: IntWidth,
        signed: bool,
        fields: &'a [BitmapField],
    },
    Ref {
        width: RefWidth,
        target: &'a RefTarget,
    },
    RefList {
        width: RefWidth,
        capacity: usize,
        targets: &'a [RefTarget],
    },
    Checksum(&'a str),
    Fingerprint(&'a FingerprintTarget),
}

fn collect_branch<'a>(
    entries: &'a indexmap::IndexMap<String, Entry>,
    abi: Abi,
    path: &mut Vec<&'a str>,
) -> Result<(LayoutBranch<'a, CollectedLeafKind<'a>>, CollectFacts), LayoutError> {
    if entries.is_empty() {
        let name = if path.is_empty() {
            "<root>".to_owned()
        } else {
            path.join(".")
        };
        return Err(layout_size_error(format!(
            "empty branch '{name}' is invalid"
        )));
    }

    let mut children = Vec::with_capacity(entries.len());
    let mut alignment = 1usize;
    let mut any_child_larger_than_one_octet = false;
    let mut has_path_refs = false;

    for (name, child) in entries {
        path.push(name.as_str());
        let (node, facts) = collect_entry(child, abi, path)?;
        path.pop();
        alignment = alignment.max(node.coordinates().alignment);
        any_child_larger_than_one_octet |= facts.larger_than_one_octet;
        has_path_refs |= facts.has_path_refs;
        children.push((name.as_str(), node));
    }

    let larger_than_one_octet = children.len() > 1 || any_child_larger_than_one_octet;
    if larger_than_one_octet {
        alignment = alignment.max(abi.family().min_aggregate_alignment());
    }

    Ok((
        LayoutBranch {
            coordinates: ResolvedCoordinates {
                offset: 0,
                size: 0,
                alignment,
            },
            children,
        },
        CollectFacts {
            larger_than_one_octet,
            has_path_refs,
        },
    ))
}

fn collect_entry<'a>(
    entry: &'a Entry,
    abi: Abi,
    path: &mut Vec<&'a str>,
) -> Result<(LayoutNode<'a, CollectedLeafKind<'a>>, CollectFacts), LayoutError> {
    match entry {
        Entry::Leaf(leaf) => {
            let scalar_abi = abi.scalar(leaf.scalar_type)?;
            let dimensions = leaf.validate_dimensions(path)?;
            let size = leaf_size(scalar_abi, dimensions)?;
            let mut has_path_refs = false;
            let kind = match &leaf.source {
                EntrySource::Name(name) => CollectedLeafKind::Name(name.as_str()),
                EntrySource::Value(value) => CollectedLeafKind::Value(value),
                EntrySource::Const(key) => CollectedLeafKind::Const(key.as_str()),
                EntrySource::Bitmap(fields) => {
                    let (width, signed) = leaf.validate_bitmap_typed(fields)?;
                    CollectedLeafKind::Bitmap {
                        width,
                        signed,
                        fields: fields.as_slice(),
                    }
                }
                EntrySource::Ref(source) => match leaf.validate_ref_typed(source)? {
                    ValidatedRef::Scalar { width, target } => {
                        has_path_refs = matches!(target, RefTarget::Path(_));
                        CollectedLeafKind::Ref { width, target }
                    }
                    ValidatedRef::List {
                        width,
                        capacity,
                        targets,
                    } => {
                        has_path_refs = targets.iter().any(|t| matches!(t, RefTarget::Path(_)));
                        CollectedLeafKind::RefList {
                            width,
                            capacity,
                            targets,
                        }
                    }
                },
                EntrySource::Checksum(key) => {
                    leaf.validate_checksum_storage()?;
                    CollectedLeafKind::Checksum(key.as_str())
                }
                EntrySource::Fingerprint(target) => {
                    leaf.validate_fingerprint()?;
                    CollectedLeafKind::Fingerprint(target)
                }
            };
            Ok((
                LayoutNode::Leaf(LayoutLeaf {
                    coordinates: ResolvedCoordinates {
                        offset: 0,
                        size,
                        alignment: scalar_abi.alignment,
                    },
                    scalar_abi,
                    scalar_type: leaf.scalar_type,
                    dimensions,
                    kind,
                }),
                CollectFacts {
                    larger_than_one_octet: size > 1,
                    has_path_refs,
                },
            ))
        }
        Entry::Branch(entries) => {
            let (branch, facts) = collect_branch(entries, abi, path)?;
            Ok((LayoutNode::Branch(branch), facts))
        }
    }
}

fn layout_branch<K>(
    branch: &mut LayoutBranch<'_, K>,
    cursor: &mut usize,
) -> Result<(), LayoutError> {
    *cursor = aligned_offset(*cursor, branch.coordinates.alignment)?;
    let offset = *cursor;
    branch.coordinates.offset = offset;
    for (_, child) in &mut branch.children {
        layout_node(child, cursor)?;
    }
    *cursor = aligned_offset(*cursor, branch.coordinates.alignment)?;
    branch.coordinates.size = *cursor - offset;
    Ok(())
}

fn layout_node<K>(node: &mut LayoutNode<'_, K>, cursor: &mut usize) -> Result<(), LayoutError> {
    match node {
        LayoutNode::Leaf(leaf) => {
            *cursor = aligned_offset(*cursor, leaf.coordinates.alignment)?;
            leaf.coordinates.offset = *cursor;
            *cursor = cursor
                .checked_add(leaf.coordinates.size)
                .ok_or_else(|| layout_size_error("leaf byte count overflow"))?;
            Ok(())
        }
        LayoutNode::Branch(branch) => layout_branch(branch, cursor),
    }
}

fn index_branch_targets<'a, K>(
    branch: &LayoutBranch<'a, K>,
    path: &mut Vec<&'a str>,
    nodes: &mut HashMap<String, ResolvedTarget>,
) {
    for (name, child) in &branch.children {
        path.push(name);
        if let LayoutNode::Branch(sub) = child {
            index_branch_targets(sub, path, nodes);
        }
        nodes.insert(path.join("."), child.target());
        path.pop();
    }
}

fn resolve_leaf_refs<'a>(
    kind: CollectedLeafKind<'a>,
    abi: Abi,
    nodes: &HashMap<String, ResolvedTarget>,
) -> Result<ResolvedLeafKind<'a>, LayoutError> {
    Ok(match kind {
        CollectedLeafKind::Name(name) => ResolvedLeafKind::Name(name),
        CollectedLeafKind::Value(value) => ResolvedLeafKind::Value(value),
        CollectedLeafKind::Const(key) => ResolvedLeafKind::Const(key),
        CollectedLeafKind::Bitmap {
            width,
            signed,
            fields,
        } => ResolvedLeafKind::Bitmap {
            width,
            signed,
            fields,
        },
        CollectedLeafKind::Ref { width, target } => ResolvedLeafKind::Ref {
            width,
            target: resolve_ref_target(target, None, abi, nodes)?,
        },
        CollectedLeafKind::RefList {
            width,
            capacity,
            targets,
        } => ResolvedLeafKind::RefList {
            width,
            capacity,
            targets: targets
                .iter()
                .enumerate()
                .map(|(index, target)| resolve_ref_target(target, Some(index), abi, nodes))
                .collect::<Result<Vec<_>, _>>()?,
        },
        CollectedLeafKind::Checksum(key) => ResolvedLeafKind::Checksum(key),
        CollectedLeafKind::Fingerprint(target) => ResolvedLeafKind::Fingerprint(target),
    })
}

fn resolve_ref_target<'a>(
    target: &'a RefTarget,
    index: Option<usize>,
    abi: Abi,
    nodes: &HashMap<String, ResolvedTarget>,
) -> Result<ResolvedRefTarget<'a>, LayoutError> {
    match target {
        RefTarget::Address(address) => Ok(ResolvedRefTarget::Address(*address)),
        RefTarget::Path(path) => {
            let resolved = nodes.get(path.as_str()).copied().ok_or_else(|| {
                let location = index
                    .map(|index| format!(" at index {index}"))
                    .unwrap_or_default();
                let mut available = nodes.keys().map(String::as_str).collect::<Vec<_>>();
                available.sort_unstable();
                layout_size_error(format!(
                    "ref target{location} '{path}' not found in block. Available fields: [{}]",
                    available.join(", ")
                ))
            })?;
            let offset_units = abi.offset_to_address_units(resolved.coordinates.offset)?;
            Ok(ResolvedRefTarget::Path(ResolvedPathRef {
                path: path.as_str(),
                kind: resolved.kind,
                offset_units,
                size: resolved.coordinates.size,
                alignment: resolved.coordinates.alignment,
            }))
        }
    }
}

fn stage_leaf<'a>(
    leaf: &LayoutLeaf<ResolvedLeafKind<'a>>,
    block_name: &'a str,
    start_address: u32,
    config: &'a Config,
    path: &[&str],
) -> Result<BoundLeafKind<'a, &'a str>, LayoutError> {
    match &leaf.kind {
        ResolvedLeafKind::Name(name) => Ok(BoundLeafKind::DataSource(name)),
        ResolvedLeafKind::Bitmap {
            width,
            signed,
            fields,
        } => Ok(BoundLeafKind::Bitmap {
            width: *width,
            signed: *signed,
            fields,
        }),
        ResolvedLeafKind::Const(key) => {
            let value = config.const_value(key)?;
            validate_literal(leaf.scalar_type, leaf.dimensions, "const", value)
                .map(BoundLeafKind::Literal)
        }
        ResolvedLeafKind::Value(value) => validate_literal(
            leaf.scalar_type,
            leaf.dimensions,
            "value",
            Cow::Borrowed(value),
        )
        .map(BoundLeafKind::Literal),
        ResolvedLeafKind::Checksum(_) if leaf.coordinates.offset == 0 => Err(
            LayoutError::InvalidLayout("Checksum must follow at least one data byte.".to_owned()),
        ),
        ResolvedLeafKind::Checksum(key) => config
            .mint
            .checksum_config(key)
            .map(BoundLeafKind::Checksum),
        ResolvedLeafKind::Ref { width, target } => {
            let address = bind_ref_target(path, *width, *target, start_address, None)?;
            Ok(BoundLeafKind::Ref {
                width: *width,
                address,
            })
        }
        ResolvedLeafKind::RefList {
            width,
            capacity,
            targets,
        } => {
            let addresses = targets
                .iter()
                .enumerate()
                .map(|(index, &target)| {
                    bind_ref_target(path, *width, target, start_address, Some(index))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(BoundLeafKind::RefList {
                width: *width,
                capacity: *capacity,
                addresses,
            })
        }
        ResolvedLeafKind::Fingerprint(target) => {
            Ok(BoundLeafKind::Fingerprint(target.block_name(block_name)))
        }
    }
}

fn validate_literal<'a>(
    scalar_type: ScalarType,
    dimensions: LeafDimensions,
    kind: &str,
    value: Cow<'a, ValueSource>,
) -> Result<ValidatedLiteral<'a>, LayoutError> {
    match dimensions {
        LeafDimensions::TwoD { .. } => Err(LayoutError::InvalidLayout(
            "2D arrays within the layout file are not supported.".to_owned(),
        )),
        LeafDimensions::Scalar => match value {
            Cow::Borrowed(ValueSource::Single(DataValue::Str(_)))
            | Cow::Owned(ValueSource::Single(DataValue::Str(_))) => {
                Err(LayoutError::InvalidLayout(format!(
                    "String {kind} requires size or SIZE; add a size of at least its byte length."
                )))
            }
            Cow::Borrowed(ValueSource::Array(_)) | Cow::Owned(ValueSource::Array(_)) => {
                Err(LayoutError::InvalidLayout(format!(
                    "Array {kind} requires size or SIZE; add a size of at least its length."
                )))
            }
            Cow::Borrowed(ValueSource::Single(scalar)) => {
                Ok(ValidatedLiteral::Scalar(Cow::Borrowed(scalar)))
            }
            Cow::Owned(ValueSource::Single(scalar)) => {
                Ok(ValidatedLiteral::Scalar(Cow::Owned(scalar)))
            }
        },
        LeafDimensions::OneD { len, strict } => match value {
            Cow::Borrowed(ValueSource::Single(DataValue::Str(text))) => {
                let width = StringWidth::from_scalar(scalar_type).ok_or_else(|| {
                    LayoutError::InvalidLayout("Strings should have type u8 or u16.".to_owned())
                })?;
                check_1d_length(text.len(), len, strict)?;
                Ok(ValidatedLiteral::String {
                    text: Cow::Borrowed(text.as_str()),
                    width,
                })
            }
            Cow::Owned(ValueSource::Single(DataValue::Str(text))) => {
                let width = StringWidth::from_scalar(scalar_type).ok_or_else(|| {
                    LayoutError::InvalidLayout("Strings should have type u8 or u16.".to_owned())
                })?;
                check_1d_length(text.len(), len, strict)?;
                Ok(ValidatedLiteral::String {
                    text: Cow::Owned(text),
                    width,
                })
            }
            Cow::Borrowed(ValueSource::Single(_)) | Cow::Owned(ValueSource::Single(_)) => {
                Err(LayoutError::InvalidLayout(format!(
                    "size/SIZE keys are forbidden with scalar {kind}; remove size/SIZE or use an array or string {kind}."
                )))
            }
            Cow::Borrowed(ValueSource::Array(values)) => {
                reject_string_elements(values)?;
                check_1d_length(values.len(), len, strict)?;
                Ok(ValidatedLiteral::Array(Cow::Borrowed(values.as_slice())))
            }
            Cow::Owned(ValueSource::Array(values)) => {
                reject_string_elements(&values)?;
                check_1d_length(values.len(), len, strict)?;
                Ok(ValidatedLiteral::Array(Cow::Owned(values)))
            }
        },
    }
}

fn reject_string_elements(values: &[DataValue]) -> Result<(), LayoutError> {
    if values
        .iter()
        .any(|value| matches!(value, DataValue::Str(_)))
    {
        return Err(LayoutError::DataValueExportFailed(
            "Cannot convert string to scalar type.".to_owned(),
        ));
    }
    Ok(())
}

fn bind_ref_target(
    path: &[&str],
    width: RefWidth,
    target: ResolvedRefTarget<'_>,
    start_address: u32,
    index: Option<usize>,
) -> Result<u64, LayoutError> {
    let address = match target {
        ResolvedRefTarget::Address(address) => address,
        ResolvedRefTarget::Path(resolved) => u64::from(start_address)
            .checked_add(resolved.offset_units)
            .ok_or_else(|| {
                LayoutError::InvalidLayout(format!(
                    "address overflow resolving ref target '{}'",
                    resolved.path
                ))
            })?,
    };
    if address > width.max_address() {
        let target_label = match target {
            ResolvedRefTarget::Path(resolved) => format!("target '{}'", resolved.path),
            ResolvedRefTarget::Address(literal) => format!("literal address 0x{literal:X}"),
        };
        let location = index
            .map(|index| format!(" at index {index}"))
            .unwrap_or_default();
        return Err(LayoutError::InvalidLayout(format!(
            "ref '{}'{location} {target_label} resolves to address 0x{address:X}, which does not fit storage type {}",
            path.join("."),
            width.scalar_type()
        )));
    }
    Ok(address)
}

fn bind_leaf_fingerprint<'a>(
    kind: BoundLeafKind<'a, &'a str>,
    fingerprints: &IndexMap<&'a str, u64>,
) -> Result<BoundLeafKind<'a, u64>, LayoutError> {
    Ok(match kind {
        BoundLeafKind::DataSource(name) => BoundLeafKind::DataSource(name),
        BoundLeafKind::Bitmap {
            width,
            signed,
            fields,
        } => BoundLeafKind::Bitmap {
            width,
            signed,
            fields,
        },
        BoundLeafKind::Literal(literal) => BoundLeafKind::Literal(literal),
        BoundLeafKind::Ref { width, address } => BoundLeafKind::Ref { width, address },
        BoundLeafKind::RefList {
            width,
            capacity,
            addresses,
        } => BoundLeafKind::RefList {
            width,
            capacity,
            addresses,
        },
        BoundLeafKind::Checksum(config) => BoundLeafKind::Checksum(config),
        BoundLeafKind::Fingerprint(target) => {
            let digest = fingerprints.get(target).copied().ok_or_else(|| {
                LayoutError::InvalidLayout(format!(
                    "fingerprint target '{target}' was not resolved"
                ))
            })?;
            BoundLeafKind::Fingerprint(digest)
        }
    })
}

fn leaf_size(scalar_abi: ScalarAbi, dimensions: LeafDimensions) -> Result<usize, LayoutError> {
    let (elements, element_size) = match dimensions {
        LeafDimensions::Scalar => (1, scalar_abi.storage_size),
        LeafDimensions::OneD { len, .. } => (len, scalar_abi.array_stride),
        LeafDimensions::TwoD { rows, cols, .. } => {
            let elements = rows
                .checked_mul(cols)
                .ok_or_else(|| layout_size_error("array element count overflow"))?;
            (elements, scalar_abi.array_stride)
        }
    };
    elements
        .checked_mul(element_size)
        .ok_or_else(|| layout_size_error("array byte count overflow"))
}

fn aligned_offset(offset: usize, alignment: usize) -> Result<usize, LayoutError> {
    let remainder = offset % alignment;
    if remainder == 0 {
        return Ok(offset);
    }
    offset
        .checked_add(alignment - remainder)
        .ok_or_else(|| layout_size_error("alignment overflow"))
}

fn layout_size_error(message: impl Into<String>) -> LayoutError {
    LayoutError::InvalidLayout(message.into())
}
