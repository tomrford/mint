use super::abi::Endianness;
use super::error::LayoutError;
use super::resolved::{
    LayoutNode, LeafDimensions, ResolvedBranch, ResolvedLayout, ResolvedLeafKind, ResolvedNode,
    ResolvedPathRef, ResolvedRef, ResolvedRefTarget, TargetKind,
};
use super::scalar_type::ScalarType;

const HASH_CONTEXT: &str = "mint block ABI fingerprint v2";

pub(crate) fn fingerprint(resolved: &ResolvedLayout<'_>) -> Result<u64, LayoutError> {
    let mut hasher = blake3::Hasher::new_derive_key(HASH_CONTEXT);
    let abi = resolved.abi();
    hasher.update(&[match abi.endianness() {
        Endianness::Little => 0,
        Endianness::Big => 1,
    }]);
    hash_usize(abi.address_unit_bits(), &mut hasher)?;
    hash_branch(&resolved.root, &mut hasher)?;

    let digest = hasher.finalize();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest.as_bytes()[..8]);
    Ok(u64::from_be_bytes(bytes))
}

fn hash_branch(
    branch: &ResolvedBranch<'_>,
    hasher: &mut blake3::Hasher,
) -> Result<(), LayoutError> {
    hasher.update(&[0]);
    hash_usize(branch.coordinates.offset, hasher)?;
    hash_usize(branch.coordinates.size, hasher)?;
    hash_usize(branch.coordinates.alignment, hasher)?;
    hash_usize(branch.children.len(), hasher)?;
    for (_, child) in &branch.children {
        hash_node(child, hasher)?;
    }
    Ok(())
}

fn hash_record(
    shape: &super::record::Shape,
    base: usize,
    hasher: &mut blake3::Hasher,
) -> Result<(), LayoutError> {
    let record = &shape.element;
    if let Some(count) = shape.len {
        // Hash a single element and its stride. The extent determines all remaining offsets.
        hasher.update(&[2]);
        hash_usize(count, hasher)?;
        hash_usize(record.size, hasher)?;
    }
    // Match the existing anonymous aggregate encoding, including absolute offsets.
    hasher.update(&[0]);
    for n in [base, record.size, record.alignment, record.members.len()] {
        hash_usize(n, hasher)?;
    }
    for member in record.members.values() {
        let offset = base + member.offset;
        match &member.kind {
            super::record::Kind::Record(record) => hash_record(record, offset, hasher)?,
            super::record::Kind::Scalar(leaf) => {
                hash_leaf(leaf, offset, hasher)?;
                hasher.update(&[0]);
            }
        }
    }
    Ok(())
}

fn hash_leaf<K>(
    leaf: &super::resolved::LayoutLeaf<K>,
    offset: usize,
    hasher: &mut blake3::Hasher,
) -> Result<(), LayoutError> {
    hasher.update(&[1]);
    hash_usize(offset, hasher)?;
    hash_usize(leaf.coordinates.size, hasher)?;
    hash_usize(leaf.coordinates.alignment, hasher)?;
    hash_usize(leaf.scalar_abi.storage_size, hasher)?;
    hash_usize(leaf.scalar_abi.alignment, hasher)?;
    hash_usize(leaf.scalar_abi.array_stride, hasher)?;
    hash_scalar(leaf.scalar_type, hasher);
    hash_dimensions(leaf.dimensions, hasher)?;
    Ok(())
}

fn hash_node(node: &ResolvedNode<'_>, hasher: &mut blake3::Hasher) -> Result<(), LayoutError> {
    match node {
        LayoutNode::Record(r) => hash_record(&r.instance.record, r.coordinates.offset, hasher),
        LayoutNode::Branch(branch) => hash_branch(branch, hasher),
        LayoutNode::Leaf(leaf) => {
            hash_leaf(leaf, leaf.coordinates.offset, hasher)?;
            match &leaf.kind {
                ResolvedLeafKind::Bitmap { fields, .. } => {
                    hasher.update(&[1]);
                    hash_usize(fields.len(), hasher)?;
                    for field in *fields {
                        hash_usize(field.bits, hasher)?;
                    }
                }
                ResolvedLeafKind::Ref(ResolvedRef::Scalar {
                    target: ResolvedRefTarget::Path(target),
                    ..
                }) => {
                    hasher.update(&[2]);
                    hash_resolved_ref_target(*target, hasher)?;
                }
                ResolvedLeafKind::Ref(ResolvedRef::Scalar {
                    target: ResolvedRefTarget::Address(_),
                    ..
                }) => {
                    hasher.update(&[2, 2]);
                }
                ResolvedLeafKind::Ref(ResolvedRef::List {
                    capacity, targets, ..
                }) => {
                    hasher.update(&[2, 3]);
                    for index in 0..*capacity {
                        match targets.get(index) {
                            Some(ResolvedRefTarget::Path(target)) => {
                                hash_resolved_ref_target(*target, hasher)?;
                            }
                            Some(ResolvedRefTarget::Address(_)) | None => {
                                hasher.update(&[2]);
                            }
                        }
                    }
                }
                ResolvedLeafKind::Input(_)
                | ResolvedLeafKind::Value(_)
                | ResolvedLeafKind::Const(_)
                | ResolvedLeafKind::Checksum(_)
                | ResolvedLeafKind::Fingerprint(_) => {
                    hasher.update(&[0]);
                }
            }
            Ok(())
        }
    }
}

fn hash_resolved_ref_target(
    target: ResolvedPathRef<'_>,
    hasher: &mut blake3::Hasher,
) -> Result<(), LayoutError> {
    hasher.update(&[match target.kind {
        TargetKind::Branch => 0,
        TargetKind::Leaf => 1,
    }]);
    hash_u64(target.offset_units, hasher);
    hash_usize(target.size, hasher)?;
    hash_usize(target.alignment, hasher)?;
    Ok(())
}

fn hash_scalar(scalar: ScalarType, hasher: &mut blake3::Hasher) {
    match scalar {
        ScalarType::U8 => {
            hasher.update(&[0]);
        }
        ScalarType::U16 => {
            hasher.update(&[1]);
        }
        ScalarType::U32 => {
            hasher.update(&[2]);
        }
        ScalarType::U64 => {
            hasher.update(&[3]);
        }
        ScalarType::I8 => {
            hasher.update(&[4]);
        }
        ScalarType::I16 => {
            hasher.update(&[5]);
        }
        ScalarType::I32 => {
            hasher.update(&[6]);
        }
        ScalarType::I64 => {
            hasher.update(&[7]);
        }
        ScalarType::F32 => {
            hasher.update(&[8]);
        }
        ScalarType::F64 => {
            hasher.update(&[9]);
        }
        ScalarType::Fixed(fixed) => {
            hasher.update(&[
                10,
                u8::from(fixed.signed),
                fixed.integer_bits,
                fixed.fractional_bits,
                fixed.total_bits(),
            ]);
        }
    };
}

fn hash_dimensions(
    dimensions: LeafDimensions,
    hasher: &mut blake3::Hasher,
) -> Result<(), LayoutError> {
    match dimensions {
        LeafDimensions::Scalar => {
            hasher.update(&[0]);
        }
        LeafDimensions::OneD { len, .. } => {
            hasher.update(&[1]);
            hash_usize(len, hasher)?;
        }
        LeafDimensions::TwoD { rows, cols, .. } => {
            hasher.update(&[2]);
            hash_usize(rows, hasher)?;
            hash_usize(cols, hasher)?;
        }
    }
    Ok(())
}

fn hash_usize(value: usize, hasher: &mut blake3::Hasher) -> Result<(), LayoutError> {
    let value = u64::try_from(value)
        .map_err(|_| LayoutError::InvalidLayout("layout value exceeds u64".to_owned()))?;
    hash_u64(value, hasher);
    Ok(())
}

fn hash_u64(value: u64, hasher: &mut blake3::Hasher) {
    hasher.update(&value.to_le_bytes());
}
