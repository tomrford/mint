//! Inspect resolved storage and parameter uses without loading any data.
//!
//! A [`Field::path`] describes where a result appears in its block. [`Source`]
//! describes where the input comes from. Several fields can read the same
//! input with different defaults and conversions.
use crate::build::LayoutStats;
use crate::layout::Layout;
use crate::layout::abi::{Abi, ScalarAbi};
pub use crate::layout::entry::LeafDimensions as Dimensions;
use crate::layout::entry::bitmap_regions;
use crate::layout::error::LayoutError;
use crate::layout::path::{self, Segment};
use crate::layout::resolved::{BoundLeafKind, LayoutNode, PlannedBlock, PlannedBranch};
use crate::layout::scalar_type::ScalarType;
use crate::layout::selection::{plan_layout, select_blocks};
use crate::layout::value::InputValue;
use std::borrow::Cow;
use std::path::Path;

#[derive(Debug)]
pub struct BlockLayout<'a> {
    /// The [layout name](Layout::name) disambiguates blocks from different files.
    pub layout: &'a Path,
    pub name: &'a str,
    pub abi: Abi,
    /// Start address in target address units.
    pub start_address: u32,
    pub layout_stats: LayoutStats,
    /// Root first, followed by each aggregate and its children in declaration order.
    pub fields: Vec<Field<'a>>,
}

/// All storage measurements are in octets, including on word-addressed targets.
#[derive(Debug)]
pub struct Field<'a> {
    /// Path relative to the block, with zero-based indices such as `axes[1].gain`. Empty for the root.
    pub path: String,
    /// Offset from the beginning of the block.
    pub offset: usize,
    pub size: usize,
    pub alignment: usize,
    pub kind: FieldKind<'a>,
}

#[derive(Debug)]
pub enum FieldKind<'a> {
    /// One array field followed by the individual records and their members.
    RecordArray {
        type_name: &'a str,
        len: usize,
        stride: usize,
    },
    Aggregate {
        type_name: Option<&'a str>,
        tail_padding: usize,
    },
    Leaf {
        scalar_type: ScalarType,
        scalar_abi: ScalarAbi,
        dimensions: Dimensions,
        source: Source<'a>,
    },
}

/// Input names may occur at more than one field or bit position.
#[derive(Debug)]
#[non_exhaustive]
pub enum Source<'a> {
    /// A scalar drawn from `name[index]`. The default applies only if the whole column is missing.
    Column {
        name: &'a str,
        index: usize,
        len: usize,
        default: Option<&'a InputValue>,
    },
    /// Scalar, array, matrix or string. The name includes any explicit binding.
    Input {
        name: Cow<'a, str>,
        default: Option<&'a InputValue>,
    },
    /// Each named region reads an input independently.
    Bitmap(Vec<BitField<'a>>),
    Literal,
    Reference,
    Checksum,
    Fingerprint,
}

#[derive(Debug)]
pub struct BitField<'a> {
    /// Offset in bits from the least significant bit of the storage integer.
    pub offset: usize,
    pub bits: usize,
    /// None for a fixed region.
    pub input: Option<&'a str>,
}

impl Layout {
    /// Inspect one block, or all blocks in declaration order. Performs the same
    /// layout resolution and binding as header generation. If you already have a
    /// plan, use [`crate::PreparedBuild::inspect`] to reuse its resolved layout.
    pub fn inspect(&self, block: Option<&str>) -> Result<Vec<BlockLayout<'_>>, LayoutError> {
        let roots = select_blocks(self, block)?;
        if roots.is_empty() {
            return Err(LayoutError::NoBlocksProvided);
        }
        let planned = plan_layout(
            self,
            roots.iter().map(|(name, block)| (name.as_str(), block)),
        )?;
        Ok(planned
            .blocks
            .iter()
            .map(|(name, plan)| describe(self.name(), name, plan))
            .collect())
    }
}

pub(crate) fn describe<'a>(
    layout: &'a Path,
    name: &'a str,
    plan: &PlannedBlock<'a>,
) -> BlockLayout<'a> {
    let mut fields = Vec::new();
    collect(&plan.root, &mut Vec::new(), &mut fields);
    BlockLayout {
        layout,
        name,
        abi: plan.abi,
        start_address: plan.block.header.start_address,
        layout_stats: plan.layout_stats,
        fields,
    }
}

fn collect<'a>(
    branch: &PlannedBranch<'a>,
    path: &mut Vec<Segment<'a>>,
    fields: &mut Vec<Field<'a>>,
) {
    let c = branch.coordinates;
    let end = branch.children.last().map_or(c.offset, |(_, child)| {
        let last = child.coordinates();
        last.offset + last.size
    });
    fields.push(Field {
        path: path::display(path),
        offset: c.offset,
        size: c.size,
        alignment: c.alignment,
        kind: FieldKind::Aggregate {
            type_name: None,
            tail_padding: c.offset + c.size - end,
        },
    });
    let parent = path.len();
    for (name, node) in &branch.children {
        path.push(Segment::Field(name));
        match node {
            LayoutNode::Record(r) => {
                use crate::layout::record::Visit;
                let Ok(()) = r.instance.record.visit(
                    &r.instance.binding,
                    r.coordinates.offset,
                    path,
                    &mut |parts, event| {
                        let path = path::display(parts);
                        fields.push(match event {
                            Visit::Array(shape, offset, len) => Field {
                                path,
                                offset,
                                size: shape.size,
                                alignment: shape.element.alignment,
                                kind: FieldKind::RecordArray {
                                    type_name: &shape.element.name,
                                    len,
                                    stride: shape.element.size,
                                },
                            },
                            Visit::Record(record, offset) => Field {
                                path,
                                offset,
                                size: record.size,
                                alignment: record.alignment,
                                kind: FieldKind::Aggregate {
                                    type_name: Some(&record.name),
                                    tail_padding: record.tail_padding,
                                },
                            },
                            Visit::Leaf(leaf) => Field {
                                path,
                                offset: leaf.coordinates.offset,
                                size: leaf.coordinates.size,
                                alignment: leaf.coordinates.alignment,
                                kind: FieldKind::Leaf {
                                    scalar_type: leaf.scalar_type,
                                    scalar_abi: leaf.scalar_abi,
                                    dimensions: leaf.dimensions,
                                    source: source(&leaf.kind),
                                },
                            },
                        });
                        Ok::<_, std::convert::Infallible>(())
                    },
                );
            }
            LayoutNode::Branch(child) => collect(child, path, fields),
            LayoutNode::Leaf(leaf) => fields.push(Field {
                path: path::display(path),
                offset: leaf.coordinates.offset,
                size: leaf.coordinates.size,
                alignment: leaf.coordinates.alignment,
                kind: FieldKind::Leaf {
                    scalar_type: leaf.scalar_type,
                    scalar_abi: leaf.scalar_abi,
                    dimensions: leaf.dimensions,
                    source: source(&leaf.kind),
                },
            }),
        }
        path.truncate(parent);
    }
}

fn source<'a>(kind: &BoundLeafKind<'a>) -> Source<'a> {
    match kind {
        BoundLeafKind::Column(c) => Source::Column {
            name: c.name,
            index: c.index,
            len: c.len,
            default: c.default,
        },
        BoundLeafKind::DataSource { name, default } => Source::Input {
            name: name.clone(),
            default: *default,
        },
        BoundLeafKind::Bitmap { fields, .. } => Source::Bitmap(
            bitmap_regions(fields)
                .map(|(offset, field)| BitField {
                    offset,
                    bits: field.bits,
                    input: field.data_name(),
                })
                .collect(),
        ),
        BoundLeafKind::Literal(_) => Source::Literal,
        BoundLeafKind::Ref { .. } | BoundLeafKind::RefList { .. } => Source::Reference,
        BoundLeafKind::Checksum(_) => Source::Checksum,
        BoundLeafKind::Fingerprint(_) => Source::Fingerprint,
    }
}
