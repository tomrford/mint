use crate::error::MintError;
use crate::layout::abi::Abi;
use crate::layout::entry::bitmap_regions;
use crate::layout::error::LayoutError;
use crate::layout::record::{Kind, Record, Shape};
use crate::layout::resolved::{
    BoundLeafKind, LayoutNode, LeafDimensions, PlannedBranch, PlannedLeaf,
};
use crate::layout::selection::{
    BlockSelector, FileSelection, NamedLayout, PreparedSelection, SelectedBlock, SelectionError,
};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

/// Generate a complete C11 header for the selected layout blocks.
pub fn generate(blocks: &[BlockSelector]) -> Result<String, MintError> {
    generate_selected(FileSelection::load(blocks)?.prepare())
}

/// Generate a C11 header from parsed layouts. Selectors refer to layout names
/// without resolving paths or reading files.
pub fn generate_from_layouts(
    layouts: &[NamedLayout],
    blocks: &[BlockSelector],
) -> Result<String, MintError> {
    generate_selected(PreparedSelection::named(layouts, blocks))
}

fn generate_selected(
    selection: Result<PreparedSelection<'_>, SelectionError>,
) -> Result<String, MintError> {
    let prepared = selection.map_err(|error| match error {
        SelectionError::Layout(error) => error.into(),
        SelectionError::InBlock {
            block,
            layout_file,
            source,
        } => MintError::InHeaderBlock {
            block_name: block,
            layout_file,
            source: Box::new((*source).into()),
        },
    })?;
    generate_prepared(&prepared)
}

pub(crate) fn generate_prepared(prepared: &PreparedSelection<'_>) -> Result<String, MintError> {
    let mut emitter = HeaderEmitter::new();
    let mut abi_layout: Option<(&Path, Abi)> = None;
    let mut includes: Option<(&Path, &[String])> = None;

    for selected in prepared.blocks() {
        let abi = selected.plan.abi;
        if let Some((first_path, first_abi)) = abi_layout {
            if (first_abi.family(), first_abi.address_unit_bits())
                != (abi.family(), abi.address_unit_bits())
            {
                return Err(header_error(format!(
                    "cannot combine incompatible ABIs in one header: '{}' uses '{}' and '{}' uses '{}'",
                    first_path.display(),
                    first_abi.name(),
                    selected.path.display(),
                    abi.name()
                ))
                .into());
            }
        } else {
            abi_layout = Some((selected.path, abi));
        }
        let configured_includes = &selected.layout.config.mint.header.includes;
        if let Some((first_path, first_includes)) = &includes {
            if *first_includes != configured_includes.as_slice() {
                return Err(header_error(format!(
                    "[mint.header].includes must match across selected layouts: '{}' and '{}' have different include lists",
                    first_path.display(),
                    selected.path.display()
                ))
                .into());
            }
        } else {
            for include in configured_includes {
                validate_include(include).map_err(|message| {
                    header_error(format!("{}: {message}", selected.path.display()))
                })?;
            }
            includes = Some((selected.path, configured_includes));
        }
        emitter
            .emit_block(&selected)
            .map_err(|source| MintError::InHeaderBlock {
                block_name: selected.name.to_owned(),
                layout_file: selected.path.display().to_string(),
                source: Box::new(source.into()),
            })?;
    }

    emitter
        .finish(includes.map(|(_, list)| list))
        .map_err(Into::into)
}

fn validate_include(include: &str) -> Result<(), String> {
    let name = include
        .strip_prefix('"')
        .and_then(|name| name.strip_suffix('"'))
        .or_else(|| {
            include
                .strip_prefix('<')
                .and_then(|name| name.strip_suffix('>'))
        });
    if name.is_some_and(|name| {
        !name.is_empty()
            && !name
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '<' | '>' | '"' | '\\'))
    }) {
        Ok(())
    } else {
        Err(format!(
            "invalid [mint.header].includes entry {include:?}: expected a non-empty header name enclosed in double quotes or angle brackets, without control characters, backslashes or nested delimiters"
        ))
    }
}

enum MacroOrigin {
    Required,
    Generated(String),
}

struct NameRegistry {
    block_prefixes: HashMap<String, String>,
    // Blocks can be moved between parsed layouts. Only the same shared
    // declaration may reuse a typedef, even when the layout path matches.
    typedefs: HashMap<String, Option<Arc<Record>>>,
    macros: HashMap<String, MacroOrigin>,
    members: HashSet<String>,
}

impl NameRegistry {
    fn new() -> Self {
        let mut macros = HashMap::new();
        macros.insert("CHAR_BIT".to_owned(), MacroOrigin::Required);
        Self {
            block_prefixes: HashMap::new(),
            typedefs: HashMap::new(),
            macros,
            members: HashSet::new(),
        }
    }

    fn add_block_prefix(&mut self, prefix: &str, block: &str) -> Result<(), LayoutError> {
        if let Some(existing) = self
            .block_prefixes
            .insert(prefix.to_owned(), block.to_owned())
        {
            return Err(header_error(format!(
                "block names '{existing}' and '{block}' both convert to macro prefix '{prefix}'"
            )));
        }
        Ok(())
    }

    fn add_macro(&mut self, name: &str, origin: String) -> Result<(), LayoutError> {
        if let Some(existing) = self
            .macros
            .insert(name.to_owned(), MacroOrigin::Generated(origin.clone()))
        {
            return Err(header_error(match existing {
                MacroOrigin::Required => {
                    format!("'{origin}' collides with the required {name} macro")
                }
                MacroOrigin::Generated(existing) => {
                    format!("'{existing}' and '{origin}' both generate macro '{name}'")
                }
            }));
        }
        Ok(())
    }

    fn register_type(
        &mut self,
        name: &str,
        record: Option<&Arc<Record>>,
    ) -> Result<bool, LayoutError> {
        if let Some(existing) = self.typedefs.get(name) {
            if let (Some(previous), Some(current)) = (existing, record)
                && Arc::ptr_eq(previous, current)
            {
                return Ok(false);
            }
            return Err(header_error(format!("duplicate C type name '{name}'")));
        }
        self.typedefs.insert(name.to_owned(), record.cloned());
        Ok(true)
    }

    fn check_member_collisions(&self, guard: &str) -> Result<(), LayoutError> {
        for name in self.typedefs.keys() {
            if name == guard || self.macros.contains_key(name) {
                return Err(header_error(format!("type '{name}' collides with a macro")));
            }
        }
        for member in &self.members {
            if let Some(origin) = self.macros.get(member) {
                return Err(header_error(match origin {
                    MacroOrigin::Required => {
                        format!("field '{member}' collides with the required {member} macro")
                    }
                    MacroOrigin::Generated(_) => {
                        format!("field '{member}' collides with a generated macro")
                    }
                }));
            }
            if member == guard {
                return Err(header_error(format!(
                    "field '{member}' collides with a generated macro"
                )));
            }
        }
        Ok(())
    }
}

struct HeaderEmitter {
    names: NameRegistry,
    records_with_arrays: HashSet<String>,
    guard: String,
    macros: String,
    typedefs: String,
    assertions: String,
}

impl HeaderEmitter {
    fn new() -> Self {
        Self {
            names: NameRegistry::new(),
            records_with_arrays: HashSet::new(),
            guard: String::from("MINT"),
            macros: String::new(),
            typedefs: String::new(),
            assertions: String::new(),
        }
    }

    fn add_macro(
        &mut self,
        name: String,
        value: String,
        origin: String,
        group_start: bool,
    ) -> Result<(), LayoutError> {
        self.names.add_macro(&name, origin)?;
        if group_start {
            self.macros.push('\n');
        }
        let _ = writeln!(self.macros, "#define {name} {value}");
        Ok(())
    }

    fn assert_offset(&mut self, ty: &str, label: &str, field: &str, offset: usize) {
        let _ = writeln!(
            self.assertions,
            "_Static_assert(offsetof({ty}, {field}) * CHAR_BIT == {offset}u * 8u, \"Mint ABI offset mismatch for {label}.{field}\");"
        );
    }

    fn emit_record(&mut self, record: &Arc<Record>) -> Result<(), LayoutError> {
        let ty = &record.name;
        if !self.names.register_type(ty, Some(record))? {
            return Ok(());
        }

        let mut fields = String::new();
        let mut has_arrays = false;
        for (name, member) in &record.members {
            self.names.members.insert(name.to_owned());
            self.assert_offset(ty, ty, name, member.offset);
            let (c_type, dimensions, fixed) = match &member.kind {
                Kind::Record(shape) => {
                    self.emit_record(&shape.element)?;
                    has_arrays |= self.records_with_arrays.contains(&shape.element.name);
                    (shape.element.name.as_str(), record_dimensions(shape), None)
                }
                Kind::Scalar(leaf) => (
                    leaf.scalar_abi.c_type,
                    leaf.dimensions,
                    leaf.scalar_type.fixed_point(),
                ),
            };
            let _ = write!(fields, "  {c_type} {name}");
            has_arrays |= !matches!(dimensions, LeafDimensions::Scalar);
            match dimensions {
                LeafDimensions::Scalar => {}
                LeafDimensions::OneD { len, .. } => {
                    let _ = write!(fields, "[{len}]");
                }
                LeafDimensions::TwoD { rows, cols, .. } => {
                    let _ = write!(fields, "[{rows}][{cols}]");
                }
            }
            if let Some(fixed) = fixed {
                let _ = writeln!(fields, "; /* {fixed} */");
            } else {
                fields.push_str(";\n");
            }
        }
        if has_arrays {
            self.records_with_arrays.insert(ty.clone());
        }
        let _ = writeln!(self.typedefs, "\ntypedef struct {{\n{fields}}} {ty};");
        let _ = writeln!(
            self.assertions,
            "_Static_assert(sizeof({ty}) * CHAR_BIT == {}u * 8u, \"Mint ABI size mismatch for {ty}\");",
            record.size
        );
        Ok(())
    }

    fn emit_block(&mut self, selected: &SelectedBlock<'_>) -> Result<(), LayoutError> {
        let block_name = selected.name;
        let block = selected.plan.block;
        let typedef_name = format!("{block_name}_t");
        let macro_prefix = to_upper_snake(block_name, "block name")?;
        self.names.add_block_prefix(&macro_prefix, block_name)?;
        self.names.register_type(&typedef_name, None)?;

        self.add_macro(
            format!("{macro_prefix}_START_ADDRESS"),
            format!("0x{:X}u", block.header.start_address),
            format!("block header '{block_name}.start_address'"),
            true,
        )?;
        self.add_macro(
            format!("{macro_prefix}_LENGTH"),
            format!("0x{:X}u", block.header.length),
            format!("block header '{block_name}.length'"),
            false,
        )?;

        let mut declaration = String::from("\ntypedef struct {\n");
        self.assertions.push('\n');

        let root = &selected.plan.root;
        let mut block_emitter = BlockEmitter {
            header: self,
            block_name,
            typedef_name: &typedef_name,
            field_path: String::new(),
            macro_path: macro_prefix.clone(),
        };
        block_emitter.emit_branch(root, 1, &mut declaration)?;

        self.typedefs.push_str(&declaration);
        let _ = writeln!(self.typedefs, "}} {typedef_name};");
        let root_size = root.coordinates.size;
        let _ = writeln!(
            self.assertions,
            "_Static_assert(sizeof({typedef_name}) * CHAR_BIT == {root_size}u * 8u, \"Mint ABI size mismatch for {typedef_name}\");"
        );

        self.guard.push('_');
        self.guard.push_str(&macro_prefix);
        Ok(())
    }

    fn finish(mut self, includes: Option<&[String]>) -> Result<String, LayoutError> {
        self.guard.push_str("_H");
        self.names.check_member_collisions(&self.guard)?;

        let mut output = String::with_capacity(
            self.macros.len()
                + self.typedefs.len()
                + self.assertions.len()
                + self.guard.len() * 3
                + 64,
        );
        let _ = writeln!(output, "#ifndef {}\n#define {}", self.guard, self.guard);
        if let Some(includes) = includes
            && !includes.is_empty()
        {
            output.push('\n');
            for include in includes {
                let _ = writeln!(output, "#include {include}");
            }
        }

        output.push_str(&self.macros);
        output.push_str(&self.typedefs);
        output.push_str(&self.assertions);
        let _ = writeln!(output, "\n#endif /* {} */", self.guard);
        Ok(output)
    }
}

fn record_dimensions(shape: &Shape) -> LeafDimensions {
    shape
        .len
        .map_or(LeafDimensions::Scalar, |len| LeafDimensions::OneD {
            len,
            strict: true,
        })
}

struct BlockEmitter<'a, 'b> {
    header: &'b mut HeaderEmitter,
    block_name: &'a str,
    typedef_name: &'a str,
    field_path: String,
    macro_path: String,
}

impl BlockEmitter<'_, '_> {
    fn emit_branch(
        &mut self,
        branch: &PlannedBranch<'_>,
        depth: usize,
        out: &mut String,
    ) -> Result<(), LayoutError> {
        let indent = "  ".repeat(depth);
        let parent_field_len = self.field_path.len();
        let parent_macro_len = self.macro_path.len();

        for &(name, ref node) in &branch.children {
            self.header.names.members.insert(name.to_owned());
            self.push_field(name)?;
            self.header.assert_offset(
                self.typedef_name,
                self.block_name,
                &self.field_path,
                node.coordinates().offset,
            );
            match node {
                LayoutNode::Record(r) => {
                    let shape = &r.instance.record;
                    self.header.emit_record(&shape.element)?;
                    let _ = write!(out, "{indent}{} {name}", shape.element.name);
                    if shape.len.is_some() {
                        let _ = write!(out, "[{}_LEN]", self.macro_path);
                    }
                    out.push_str(";\n");
                    self.emit_record_dimensions(shape)?;
                }
                LayoutNode::Branch(sub) => {
                    let _ = writeln!(out, "{indent}struct {{");
                    self.emit_branch(sub, depth + 1, out)?;
                    let _ = writeln!(out, "{indent}}} {name};");
                }
                LayoutNode::Leaf(leaf) => {
                    self.emit_leaf_macros(leaf)?;
                    self.emit_leaf_field(name, leaf, &indent, out);
                }
            }

            self.field_path.truncate(parent_field_len);
            self.macro_path.truncate(parent_macro_len);
        }
        Ok(())
    }

    fn push_field(&mut self, name: &str) -> Result<(), LayoutError> {
        if !self.field_path.is_empty() {
            self.field_path.push('.');
        }
        self.field_path.push_str(name);

        let segment = to_upper_snake(name, "field name")?;
        self.macro_path.push('_');
        self.macro_path.push_str(&segment);
        Ok(())
    }

    // Dimension macros belong to each block path, even when the typedef is shared.
    fn emit_record_dimensions(&mut self, shape: &Shape) -> Result<(), LayoutError> {
        self.emit_dimensions(record_dimensions(shape))?;
        let record = &shape.element;
        if !self.header.records_with_arrays.contains(&record.name) {
            return Ok(());
        }
        for (name, member) in &record.members {
            let paths = (self.field_path.len(), self.macro_path.len());
            self.push_field(name)?;
            match &member.kind {
                Kind::Record(nested) => self.emit_record_dimensions(nested)?,
                Kind::Scalar(leaf) => self.emit_dimensions(leaf.dimensions)?,
            }
            self.field_path.truncate(paths.0);
            self.macro_path.truncate(paths.1);
        }
        Ok(())
    }

    fn emit_dimensions(&mut self, dimensions: LeafDimensions) -> Result<(), LayoutError> {
        match dimensions {
            LeafDimensions::Scalar => {}
            LeafDimensions::OneD { len, .. } => {
                self.header.add_macro(
                    format!("{}_LEN", self.macro_path),
                    format!("{len}u"),
                    format!("array '{}#{}'", self.block_name, self.field_path),
                    true,
                )?;
            }
            LeafDimensions::TwoD { rows, cols, .. } => {
                let origin = format!("array '{}#{}'", self.block_name, self.field_path);
                self.header.add_macro(
                    format!("{}_ROWS", self.macro_path),
                    format!("{rows}u"),
                    origin.clone(),
                    true,
                )?;
                self.header.add_macro(
                    format!("{}_COLS", self.macro_path),
                    format!("{cols}u"),
                    origin,
                    false,
                )?;
            }
        }

        Ok(())
    }

    fn emit_leaf_macros(&mut self, leaf: &PlannedLeaf<'_>) -> Result<(), LayoutError> {
        self.emit_dimensions(leaf.dimensions)?;
        match &leaf.kind {
            BoundLeafKind::Bitmap { width, fields, .. } => {
                let storage_bits = usize::from(width.bits());
                for (shift, field) in bitmap_regions(fields) {
                    if let Some(data_name) = field.data_name() {
                        let region = to_upper_snake(data_name, "bitmap data-source name")?;
                        let origin = format!(
                            "bitmap region '{}' in '{}#{}'",
                            data_name, self.block_name, self.field_path
                        );
                        let prefix = format!("{}_{region}", self.macro_path);
                        self.header.add_macro(
                            format!("{prefix}_SHIFT"),
                            format!("{shift}u"),
                            origin.clone(),
                            true,
                        )?;
                        self.header.add_macro(
                            format!("{prefix}_MASK"),
                            bitmap_mask(storage_bits, field.bits, shift),
                            origin,
                            false,
                        )?;
                    }
                }
            }
            BoundLeafKind::Fingerprint(value) => {
                self.header.add_macro(
                    format!("{}_FINGERPRINT", self.macro_path),
                    format!("UINT64_C(0x{value:016X})"),
                    format!("fingerprint '{}#{}'", self.block_name, self.field_path),
                    true,
                )?;
            }
            BoundLeafKind::Column(_)
            | BoundLeafKind::DataSource { .. }
            | BoundLeafKind::Literal(_)
            | BoundLeafKind::Ref { .. }
            | BoundLeafKind::RefList { .. }
            | BoundLeafKind::Checksum(_) => {}
        }

        Ok(())
    }

    fn emit_leaf_field(&self, name: &str, leaf: &PlannedLeaf<'_>, indent: &str, out: &mut String) {
        let c_type = leaf.scalar_abi.c_type;
        let _ = write!(out, "{indent}{c_type} {name}");
        match leaf.dimensions {
            LeafDimensions::Scalar => {}
            LeafDimensions::OneD { .. } => {
                let _ = write!(out, "[{}_LEN]", self.macro_path);
            }
            LeafDimensions::TwoD { .. } => {
                let _ = write!(out, "[{0}_ROWS][{0}_COLS]", self.macro_path);
            }
        }
        match &leaf.kind {
            BoundLeafKind::Bitmap { .. } => {
                let _ = writeln!(out, "; /* bitmap storage */");
            }
            BoundLeafKind::RefList { .. } => {
                let _ = writeln!(out, "; /* ref addresses */");
            }
            BoundLeafKind::Ref { .. } => {
                let _ = writeln!(out, "; /* ref address */");
            }
            BoundLeafKind::Fingerprint(_) => {
                let _ = writeln!(out, "; /* fingerprint */");
            }
            BoundLeafKind::Column(_)
            | BoundLeafKind::DataSource { .. }
            | BoundLeafKind::Literal(_)
            | BoundLeafKind::Checksum(_) => {
                if let Some(fixed) = leaf.scalar_type.fixed_point() {
                    let _ = writeln!(out, "; /* {fixed} */");
                } else {
                    let _ = writeln!(out, ";");
                }
            }
        }
    }
}

fn bitmap_mask(storage_bits: usize, region_bits: usize, shift: usize) -> String {
    let base = if region_bits == 64 {
        u64::MAX
    } else {
        (1u64 << region_bits) - 1
    };
    let mask = ((base as u128) << shift) as u64;
    format!(
        "UINT{storage_bits}_C(0x{mask:0width$X})",
        width = storage_bits / 4
    )
}

fn to_upper_snake(value: &str, kind: &str) -> Result<String, LayoutError> {
    let chars = value.chars().collect::<Vec<_>>();
    let mut output = String::new();
    let mut previous_was_separator = true;

    for (index, character) in chars.iter().copied().enumerate() {
        if !character.is_ascii_alphanumeric() {
            if !output.is_empty() && !previous_was_separator {
                output.push('_');
            }
            previous_was_separator = true;
            continue;
        }

        let previous = index.checked_sub(1).and_then(|i| chars.get(i)).copied();
        let next = chars.get(index + 1).copied();
        let word_boundary = character.is_ascii_uppercase()
            && !previous_was_separator
            && (previous.is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                || (previous.is_some_and(|c| c.is_ascii_uppercase())
                    && next.is_some_and(|c| c.is_ascii_lowercase())));
        if word_boundary {
            output.push('_');
        }
        output.push(character.to_ascii_uppercase());
        previous_was_separator = false;
    }

    while output.ends_with('_') {
        output.pop();
    }
    if output.is_empty() {
        return Err(header_error(format!(
            "{kind} '{value}' does not contain an ASCII letter or digit"
        )));
    }
    if output.starts_with(|character: char| character.is_ascii_digit()) {
        output.insert(0, '_');
    }
    Ok(output)
}

fn header_error(message: impl Into<String>) -> LayoutError {
    LayoutError::HeaderGenerationFailed(message.into())
}
