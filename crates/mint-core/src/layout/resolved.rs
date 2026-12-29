use super::MAX_RESOLVED_BLOCK_SIZE;
use super::abi::{Abi, ScalarAbi, checked_octet_range};
use super::block::{Block, Config, Entry};
pub(crate) use super::entry::LeafDimensions;
use super::entry::{
    BitmapField, EntrySource, FingerprintTarget, Input, RefTarget, RefWidth, ValidatedRef,
};
use super::error::{LayoutError, in_field_path};
use super::record::{Instance, Kind, Shape};
use super::scalar_type::{IntWidth, ScalarType};
use super::settings::ChecksumConfig;
use super::value::{DataValue, InputValue, ValueSource};
use crate::build::LayoutStats;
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

pub(crate) enum ResolvedRef<'a> {
    Scalar {
        width: RefWidth,
        target: ResolvedRefTarget<'a>,
    },
    List {
        width: RefWidth,
        capacity: usize,
        targets: Vec<ResolvedRefTarget<'a>>,
    },
}

pub(crate) struct LayoutBranch<'a, K> {
    pub(crate) coordinates: ResolvedCoordinates,
    pub(crate) children: Vec<(&'a str, LayoutNode<'a, K>)>,
}

#[derive(Clone, Copy)]
pub(crate) struct RecordUse<'a> {
    pub coordinates: ResolvedCoordinates,
    pub instance: &'a Instance,
}

pub(crate) enum LayoutNode<'a, K> {
    Record(RecordUse<'a>),
    Branch(LayoutBranch<'a, K>),
    Leaf(LayoutLeaf<K>),
}

#[derive(Debug)]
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
                LayoutNode::Record(r) => LayoutNode::Record(r),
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
                LayoutNode::Record(r) => LayoutNode::Record(*r),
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
            Self::Record(r) => r.coordinates,
            Self::Branch(branch) => branch.coordinates,
            Self::Leaf(leaf) => leaf.coordinates,
        }
    }

    fn coordinates_mut(&mut self) -> &mut ResolvedCoordinates {
        match self {
            Self::Record(r) => &mut r.coordinates,
            Self::Branch(branch) => &mut branch.coordinates,
            Self::Leaf(leaf) => &mut leaf.coordinates,
        }
    }

    fn target(&self) -> ResolvedTarget {
        ResolvedTarget {
            coordinates: self.coordinates(),
            kind: match self {
                Self::Record(_) | Self::Branch(_) => TargetKind::Branch,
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
    field_capacity: usize,
    abi: Abi,
}

pub(crate) enum ResolvedLeafKind<'a, R = ResolvedRef<'a>> {
    Input(&'a Input),
    Value(&'a ValueSource),
    Const(&'a str),
    Bitmap {
        width: IntWidth,
        signed: bool,
        fields: &'a [BitmapField],
    },
    Ref(R),
    Checksum(&'a str),
    Fingerprint(&'a FingerprintTarget),
}

impl<'a, R> ResolvedLeafKind<'a, R> {
    fn try_map_ref<U>(
        self,
        map: impl FnOnce(R) -> Result<U, LayoutError>,
    ) -> Result<ResolvedLeafKind<'a, U>, LayoutError> {
        Ok(match self {
            Self::Input(input) => ResolvedLeafKind::Input(input),
            Self::Value(value) => ResolvedLeafKind::Value(value),
            Self::Const(key) => ResolvedLeafKind::Const(key),
            Self::Bitmap {
                width,
                signed,
                fields,
            } => ResolvedLeafKind::Bitmap {
                width,
                signed,
                fields,
            },
            Self::Ref(reference) => ResolvedLeafKind::Ref(map(reference)?),
            Self::Checksum(key) => ResolvedLeafKind::Checksum(key),
            Self::Fingerprint(target) => ResolvedLeafKind::Fingerprint(target),
        })
    }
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

#[derive(Debug)]
pub(crate) enum ValidatedLiteral<'a> {
    Scalar(Cow<'a, DataValue>),
    Array(Cow<'a, [DataValue]>),
    String {
        text: Cow<'a, str>,
        width: StringWidth,
    },
}

pub(crate) enum BoundLeafKind<'a, F = u64> {
    Column(super::record::Column<'a>),
    DataSource {
        name: Cow<'a, str>,
        default: Option<&'a InputValue>,
    },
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
    layout_stats: LayoutStats,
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
            layout_stats: self.layout_stats,
            abi: self.abi,
            allocation: self.allocation,
            root,
        })
    }
}

pub(crate) struct PlannedBlock<'a> {
    pub(crate) block: &'a Block,
    pub(crate) layout_stats: LayoutStats,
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
        root.make_absolute();

        let mut nodes = TargetIndex::default();
        if facts.has_path_refs {
            index_branch_targets(&root, &mut Vec::new(), &mut nodes);
        }
        let root = root.try_map_leaves(&mut Vec::new(), &mut |path, kind| {
            kind.try_map_ref(|reference| resolve_ref(reference, abi, &nodes))
                .map_err(|error| in_field_path(path, error))
        })?;

        Ok(Self {
            root,
            abi,
            field_capacity: facts.field_capacity,
        })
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
            layout_stats: LayoutStats {
                allocated_size: block.header.length,
                reserved_size: total_size as u32,
                alignment_padding: (total_size - self.field_capacity) as u32,
            },
            abi: self.abi,
            allocation,
            root,
            fingerprint_targets,
        })
    }
}

pub(crate) fn check_matrix(
    data: &[Vec<DataValue>],
    rows: usize,
    cols: usize,
    strict_size: bool,
) -> Result<(), LayoutError> {
    if data.iter().any(|row| row.len() != cols) {
        return Err(LayoutError::DataValueExportFailed(
            "2D array column count mismatch.".to_owned(),
        ));
    }

    if data.len() > rows {
        return Err(LayoutError::DataValueExportFailed(
            "2D array row count greater than defined size.".to_owned(),
        ));
    }

    if strict_size && data.len() < rows {
        return Err(LayoutError::DataValueExportFailed(
            "2D array row count smaller than defined size (exact_size = true).".to_owned(),
        ));
    }

    Ok(())
}

pub(crate) fn check_1d_length(length: usize, size: usize, strict: bool) -> Result<(), LayoutError> {
    if length > size {
        return Err(LayoutError::DataValueExportFailed(
            "Array/string is larger than defined size.".to_owned(),
        ));
    }
    if strict && length < size {
        return Err(LayoutError::DataValueExportFailed(
            "Array/string is smaller than defined size (exact_size = true).".to_owned(),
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
    field_capacity: usize,
    has_path_refs: bool,
}

// Both named and inline structures place their members relative to the start
// of the structure. Only inline branches need to be rebased onto the block.
pub(super) struct AggregateLayout {
    pub end: usize,
    pub capacity: usize,
    alignment: usize,
}

impl AggregateLayout {
    pub fn new() -> Self {
        Self {
            end: 0,
            capacity: 0,
            alignment: 1,
        }
    }

    pub fn place(
        &mut self,
        member: ResolvedCoordinates,
        capacity: usize,
    ) -> Result<usize, LayoutError> {
        let offset = aligned_offset(self.end, member.alignment)?;
        self.end = offset
            .checked_add(member.size)
            .ok_or_else(|| layout_size_error("aggregate size limit exceeded"))?;
        self.alignment = self.alignment.max(member.alignment);
        // Capacity excludes padding and cannot exceed the checked extent.
        self.capacity += capacity;
        Ok(offset)
    }

    pub fn finish(&self, abi: Abi) -> Result<ResolvedCoordinates, LayoutError> {
        let alignment = if self.end > 1 {
            self.alignment.max(abi.family().min_aggregate_alignment())
        } else {
            self.alignment
        };
        let size = aligned_offset(self.end, alignment)?;
        if size > MAX_RESOLVED_BLOCK_SIZE {
            return Err(layout_size_error(format!(
                "resolved layout size ({size} octets) exceeds Mint's materialized block limit ({MAX_RESOLVED_BLOCK_SIZE} octets)"
            )));
        }
        Ok(ResolvedCoordinates {
            offset: 0,
            size,
            alignment,
        })
    }
}

type CollectedLeafKind<'a> = ResolvedLeafKind<'a, ValidatedRef<'a>>;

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
    let mut layout = AggregateLayout::new();
    let mut has_path_refs = false;

    for (name, child) in entries {
        path.push(name.as_str());
        let (mut node, facts) = collect_entry(child, abi, path)?;
        path.pop();
        let coordinates = node.coordinates_mut();
        coordinates.offset = layout.place(*coordinates, facts.field_capacity)?;
        has_path_refs |= facts.has_path_refs;
        children.push((name.as_str(), node));
    }

    Ok((
        LayoutBranch {
            coordinates: layout.finish(abi)?,
            children,
        },
        CollectFacts {
            field_capacity: layout.capacity,
            has_path_refs,
        },
    ))
}

pub(super) fn resolve_storage<K>(
    storage: super::entry::Storage,
    abi: Abi,
    path: &[&str],
    kind: K,
) -> Result<LayoutLeaf<K>, LayoutError> {
    let scalar_abi = abi.scalar(storage.scalar_type)?;
    let dimensions = storage.validate_dimensions(path)?;
    Ok(LayoutLeaf {
        coordinates: ResolvedCoordinates {
            offset: 0,
            size: leaf_size(scalar_abi, dimensions)?,
            alignment: scalar_abi.alignment,
        },
        scalar_abi,
        scalar_type: storage.scalar_type,
        dimensions,
        kind,
    })
}

fn collect_entry<'a>(
    entry: &'a Entry,
    abi: Abi,
    path: &mut Vec<&'a str>,
) -> Result<(LayoutNode<'a, CollectedLeafKind<'a>>, CollectFacts), LayoutError> {
    match entry {
        Entry::Leaf(leaf) => {
            let storage = leaf.storage;
            let mut has_path_refs = false;
            let kind = match &leaf.source {
                EntrySource::Input(input) => CollectedLeafKind::Input(input),
                EntrySource::Value(value) => CollectedLeafKind::Value(value),
                EntrySource::Const(key) => CollectedLeafKind::Const(key.as_str()),
                EntrySource::Bitmap(fields) => {
                    let (width, signed) = storage.validate_bitmap_typed(fields)?;
                    CollectedLeafKind::Bitmap {
                        width,
                        signed,
                        fields: fields.as_slice(),
                    }
                }
                EntrySource::Ref(source) => {
                    let validated = storage.validate_ref_typed(source)?;
                    has_path_refs = match &validated {
                        ValidatedRef::Scalar { target, .. } => matches!(target, RefTarget::Path(_)),
                        ValidatedRef::List { targets, .. } => {
                            targets.iter().any(|t| matches!(t, RefTarget::Path(_)))
                        }
                    };
                    CollectedLeafKind::Ref(validated)
                }
                EntrySource::Checksum(key) => {
                    storage.validate_checksum_storage()?;
                    CollectedLeafKind::Checksum(key.as_str())
                }
                EntrySource::Fingerprint(target) => {
                    storage.validate_fingerprint()?;
                    CollectedLeafKind::Fingerprint(target)
                }
            };
            let field = resolve_storage(storage, abi, path, kind)?;
            let field_capacity = field.capacity()?;
            Ok((
                LayoutNode::Leaf(field),
                CollectFacts {
                    field_capacity,
                    has_path_refs,
                },
            ))
        }
        Entry::Record(instance) => {
            let record = &instance.record;
            if record.element.abi != abi {
                return Err(layout_size_error("record ABI differs from layout ABI"));
            }
            let coordinates = ResolvedCoordinates {
                offset: 0,
                size: record.size,
                alignment: record.element.alignment,
            };
            Ok((
                LayoutNode::Record(RecordUse {
                    coordinates,
                    instance,
                }),
                CollectFacts {
                    field_capacity: record.capacity,
                    has_path_refs: false,
                },
            ))
        }
        Entry::Branch(entries) => {
            let (branch, facts) = collect_branch(entries, abi, path)?;
            Ok((LayoutNode::Branch(branch), facts))
        }
    }
}

impl<K> LayoutBranch<'_, K> {
    fn make_absolute(&mut self) {
        for (_, child) in &mut self.children {
            child.coordinates_mut().offset += self.coordinates.offset;
            if let LayoutNode::Branch(branch) = child {
                branch.make_absolute();
            }
        }
    }
}

fn index_branch_targets<'a, K>(
    branch: &LayoutBranch<'a, K>,
    path: &mut Vec<&'a str>,
    nodes: &mut TargetIndex<'a>,
) {
    for (name, child) in &branch.children {
        path.push(name);
        if let LayoutNode::Branch(sub) = child {
            index_branch_targets(sub, path, nodes);
        }
        if let LayoutNode::Record(r) = child {
            nodes.records.insert(path.join("."), *r);
        }
        nodes.fields.insert(path.join("."), child.target());
        path.pop();
    }
}

#[derive(Default)]
struct TargetIndex<'a> {
    fields: HashMap<String, ResolvedTarget>,
    records: HashMap<String, RecordUse<'a>>,
}

impl TargetIndex<'_> {
    fn get(&self, path: &str) -> Option<ResolvedTarget> {
        if let Some(target) = self.fields.get(path) {
            return Some(*target);
        }
        for (split, _) in path.match_indices(['.', '[']) {
            if let Some(r) = self.records.get(&path[..split]) {
                return record_target(&r.instance.record, r.coordinates.offset, &path[split..]);
            }
        }
        None
    }
}

// Resolve only the requested element. The index contains one entry per record declaration.
fn record_target(shape: &Shape, mut base: usize, mut path: &str) -> Option<ResolvedTarget> {
    if let Some(len) = shape.len
        && !path.is_empty()
    {
        let (digits, rest) = path.strip_prefix('[')?.split_once(']')?;
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let index = digits.parse::<usize>().ok()?;
        if index >= len {
            return None;
        }
        base += index * shape.element.size;
        path = rest;
        if path.is_empty() {
            return Some(ResolvedTarget {
                kind: TargetKind::Branch,
                coordinates: ResolvedCoordinates {
                    offset: base,
                    size: shape.element.size,
                    alignment: shape.element.alignment,
                },
            });
        }
    }
    let rest = path.strip_prefix('.')?;
    let split = rest.find(['.', '[']).unwrap_or(rest.len());
    let member = shape.element.members.get(&rest[..split])?;
    let coordinates = member.kind.coordinates(base + member.offset);
    match &member.kind {
        Kind::Record(nested) if split < rest.len() => {
            record_target(nested, coordinates.offset, &rest[split..])
        }
        Kind::Record(_) => Some(ResolvedTarget {
            coordinates,
            kind: TargetKind::Branch,
        }),
        Kind::Scalar(_) if split == rest.len() => Some(ResolvedTarget {
            coordinates,
            kind: TargetKind::Leaf,
        }),
        _ => None,
    }
}

fn resolve_ref<'a>(
    reference: ValidatedRef<'a>,
    abi: Abi,
    nodes: &TargetIndex<'_>,
) -> Result<ResolvedRef<'a>, LayoutError> {
    match reference {
        ValidatedRef::Scalar { width, target } => Ok(ResolvedRef::Scalar {
            width,
            target: resolve_ref_target(target, None, abi, nodes)?,
        }),
        ValidatedRef::List {
            width,
            capacity,
            targets,
        } => Ok(ResolvedRef::List {
            width,
            capacity,
            targets: targets
                .iter()
                .enumerate()
                .map(|(index, target)| resolve_ref_target(target, Some(index), abi, nodes))
                .collect::<Result<Vec<_>, _>>()?,
        }),
    }
}

fn resolve_ref_target<'a>(
    target: &'a RefTarget,
    index: Option<usize>,
    abi: Abi,
    nodes: &TargetIndex<'_>,
) -> Result<ResolvedRefTarget<'a>, LayoutError> {
    match target {
        RefTarget::Address(address) => Ok(ResolvedRefTarget::Address(*address)),
        RefTarget::Path(path) => {
            let resolved = nodes.get(path).ok_or_else(|| {
                let location = index
                    .map(|index| format!(" at index {index}"))
                    .unwrap_or_default();
                let mut available = nodes.fields.keys().map(String::as_str).collect::<Vec<_>>();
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
        ResolvedLeafKind::Input(input) => {
            let default = input.default.as_ref();
            if let Some(value) = default {
                validate_default(value, leaf.scalar_type, leaf.dimensions)?;
            }
            let name = input
                .name
                .as_deref()
                .map(Cow::Borrowed)
                .unwrap_or_else(|| Cow::Owned(path.join(".")));
            Ok(BoundLeafKind::DataSource { name, default })
        }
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
        ResolvedLeafKind::Ref(ResolvedRef::Scalar { width, target }) => {
            let address = bind_ref_target(path, *width, *target, start_address, None)?;
            Ok(BoundLeafKind::Ref {
                width: *width,
                address,
            })
        }
        ResolvedLeafKind::Ref(ResolvedRef::List {
            width,
            capacity,
            targets,
        }) => {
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

enum SplitValue<'a> {
    Scalar(Cow<'a, DataValue>),
    Str(Cow<'a, str>),
    Array(Cow<'a, [DataValue]>),
}

fn split_value(value: Cow<'_, ValueSource>) -> SplitValue<'_> {
    match value {
        Cow::Borrowed(ValueSource::Single(DataValue::Str(text))) => {
            SplitValue::Str(Cow::Borrowed(text.as_str()))
        }
        Cow::Owned(ValueSource::Single(DataValue::Str(text))) => SplitValue::Str(Cow::Owned(text)),
        Cow::Borrowed(ValueSource::Single(scalar)) => SplitValue::Scalar(Cow::Borrowed(scalar)),
        Cow::Owned(ValueSource::Single(scalar)) => SplitValue::Scalar(Cow::Owned(scalar)),
        Cow::Borrowed(ValueSource::Array(values)) => {
            SplitValue::Array(Cow::Borrowed(values.as_slice()))
        }
        Cow::Owned(ValueSource::Array(values)) => SplitValue::Array(Cow::Owned(values)),
    }
}

pub(super) fn validate_default(
    value: &InputValue,
    scalar_type: ScalarType,
    dimensions: LeafDimensions,
) -> Result<(), LayoutError> {
    match (dimensions, value) {
        (LeafDimensions::Scalar, InputValue::Scalar(DataValue::Str(_))) => {
            Err(LayoutError::InvalidLayout(
                "String default requires a one-dimensional array type.".into(),
            ))
        }
        (LeafDimensions::Scalar, InputValue::Scalar(_)) => Ok(()),
        (LeafDimensions::OneD { .. }, InputValue::OneD(value)) => {
            validate_literal(scalar_type, dimensions, "default", Cow::Borrowed(value)).map(drop)
        }
        (LeafDimensions::TwoD { rows, cols, strict }, InputValue::TwoD(data)) => {
            check_matrix(data, rows, cols, strict)?;
            if data
                .iter()
                .flatten()
                .any(|v| matches!(v, DataValue::Str(_)))
            {
                return Err(LayoutError::InvalidLayout(
                    "Matrix default requires numeric or boolean elements.".into(),
                ));
            }
            Ok(())
        }
        _ => Err(LayoutError::InvalidLayout(
            "Default has the wrong dimensions.".into(),
        )),
    }
}

pub(super) fn validate_literal<'a>(
    scalar_type: ScalarType,
    dimensions: LeafDimensions,
    kind: &str,
    value: Cow<'a, ValueSource>,
) -> Result<ValidatedLiteral<'a>, LayoutError> {
    match (dimensions, split_value(value)) {
        (LeafDimensions::TwoD { .. }, _) => Err(LayoutError::InvalidLayout(
            "2D arrays within the layout file are not supported.".to_owned(),
        )),
        (LeafDimensions::Scalar, SplitValue::Str(_)) => Err(LayoutError::InvalidLayout(format!(
            "String {kind} requires a one-dimensional array type. Use u8[N] or u16[N] with room for all UTF-8 bytes."
        ))),
        (LeafDimensions::Scalar, SplitValue::Array(_)) => Err(LayoutError::InvalidLayout(format!(
            "Array {kind} requires a one-dimensional array type. Use an extent at least as large as the array."
        ))),
        (LeafDimensions::Scalar, SplitValue::Scalar(scalar)) => {
            Ok(ValidatedLiteral::Scalar(scalar))
        }
        (LeafDimensions::OneD { len, strict }, SplitValue::Str(text)) => {
            let width = StringWidth::from_scalar(scalar_type).ok_or_else(|| {
                LayoutError::InvalidLayout("Strings should have type u8 or u16.".to_owned())
            })?;
            check_1d_length(text.len(), len, strict)?;
            Ok(ValidatedLiteral::String { text, width })
        }
        (LeafDimensions::OneD { .. }, SplitValue::Scalar(_)) => {
            Err(LayoutError::InvalidLayout(format!(
                "Array dimensions are invalid for scalar {kind}. Remove the dimensions or use an array or string {kind}."
            )))
        }
        (LeafDimensions::OneD { len, strict }, SplitValue::Array(values)) => {
            if values
                .iter()
                .any(|value| matches!(value, DataValue::Str(_)))
            {
                return Err(LayoutError::DataValueExportFailed(
                    "Cannot convert string to scalar type.".to_owned(),
                ));
            }
            check_1d_length(values.len(), len, strict)?;
            Ok(ValidatedLiteral::Array(values))
        }
    }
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
        BoundLeafKind::Column(column) => BoundLeafKind::Column(column),
        BoundLeafKind::DataSource { name, default } => BoundLeafKind::DataSource { name, default },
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

impl<K> LayoutLeaf<K> {
    // Only stored scalars count towards field capacity. Stride gaps are ABI padding.
    pub(super) fn capacity(&self) -> Result<usize, LayoutError> {
        Ok(element_count(self.dimensions)? * self.scalar_abi.storage_size)
    }
}

fn element_count(dimensions: LeafDimensions) -> Result<usize, LayoutError> {
    match dimensions {
        LeafDimensions::Scalar => Ok(1),
        LeafDimensions::OneD { len, .. } => Ok(len),
        LeafDimensions::TwoD { rows, cols, .. } => rows
            .checked_mul(cols)
            .ok_or_else(|| layout_size_error("array element count overflow")),
    }
}

fn leaf_size(scalar_abi: ScalarAbi, dimensions: LeafDimensions) -> Result<usize, LayoutError> {
    if dimensions == LeafDimensions::Scalar {
        return Ok(scalar_abi.storage_size);
    }
    element_count(dimensions)?
        .checked_mul(scalar_abi.array_stride)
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
