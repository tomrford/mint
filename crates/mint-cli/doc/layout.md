# Layout files

A layout is a TOML file describing one or more blocks. Each block is a contiguous memory region, normally one C struct stored at a known flash address. See `doc/examples/block.toml` and `doc/examples/blocks.h` in the repository for a full example.

## File structure

```toml
[mint]
abi = "generic-le"

[config.header]
start_address = 0x8000
length = 0x100

[config.data]
version = { name = "Version", type = "u16" }
```

Save the layout with a `.toml` extension. Set `abi` once in `[mint]` and supply a `header` and `data` table for each block. Mint rejects unknown settings. Whole-file selectors process blocks in declaration order. The rest of this page uses layout fragments.

Block names and every field path segment must be C identifiers matching `[_a-zA-Z][_a-zA-Z0-9]*` that are not C11 keywords or reserved underscore forms: block names cannot start with `_`, and field names cannot start with `__` or `_` followed by an uppercase letter. Quoted dotted data keys such as `"device.id"` are rejected because they would create one flat field; use unquoted dotted keys or nested tables. Other strings, such as data-source names, ref targets, const names and checksum names, are values and are quoted.

## ABI profiles

The required `abi` selects the layout rules for every block in the file. `mint abi list` prints the accepted names and `mint abi show ABI` prints a profile's scalar storage sizes, alignments, array strides and C types.

| ABI | Byte order | Address unit | Verification |
| --- | --- | --- | --- |
| `generic-le` | little-endian | 8 bits | Continuously checked with GCC (`arm-none-eabi`), little-endian |
| `generic-be` | big-endian | 8 bits | Continuously checked with GCC (`arm-none-eabi`), big-endian |
| `arm-aapcs32-le` | little-endian | 8 bits | Continuously checked with GCC (`arm-none-eabi`), AAPCS soft-float Cortex-M3 |
| `tricore-eabi-le` | little-endian | 8 bits | Manually validated with HighTec TriCore GCC 4.9.4 (HDP-v4.9.4.1), default core and `-mtc162` |
| `riscv-ilp32-le` | little-endian | 8 bits | Continuously checked with GCC (`riscv32-none-elf`), RV32IMAC ILP32 |
| `ti-c28x-eabi` | little-endian | 16 bits | Continuously checked with TI C2000 CGT EABI |

"Continuously checked" means CI compiles headers generated for representative layouts with that compiler and checks scalar storage and alignment, array stride, nested aggregates, field offsets, final size, byte order and `CHAR_BIT`. "Manually validated" records a one-off result for the stated compiler version and flags.

### Aggregate layout

Every leaf takes its storage size, alignment, array stride, and type availability from the selected profile (inspect exact per-type tables with `mint abi show ABI`).

Dotted paths form nested aggregates. Fields are placed in declaration order, and a branch sits where its first field appears, with its children in their own declaration order. Each branch aligns to its most strictly aligned child. TriCore and C28x raise the alignment of aggregates larger than one octet to at least two octets. Each struct, including the root, has enough tail padding to make its size a multiple of its alignment. Gaps and tail padding use the block's `padding` byte. Packed structs are unsupported.

Mint reports sizes in octets. To compare with C, use `sizeof(config_t) * CHAR_BIT / 8`. On C28x, for example, `sizeof` counts 16-bit words.

### Addresses and output

`start_address` and stored ref addresses use the ABI's address units. Sizes, offsets and `length` use octets. Both `--format hex` and `--format mot` write octet-addressed records.

On C28x a block starting at word address `0x1000` appears at `0x2000` in the image. A ref to the block's first field still stores `0x1000`. Use an even `--record-width`. Tools that require TI's word-addressed HEX dialect must convert the output downstream.

## Block header

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `start_address` | `u32` | required | Block address in target address units |
| `length` | `u32` | required | Allocated octets |
| `padding` | `u8` | `0xFF` | Fill for alignment gaps, tail padding and unused array and string elements |

The resolved data must fit in `length` and in mint's 256 MiB in-memory limit. On profiles with address units wider than one octet, `length` and the resolved data size must be multiples of the unit width. The block's octet-addressed output range must fit the 32-bit address space.

## Constants

`[mint.const]` holds reusable literals with the same shapes as a field `value`: scalars, booleans, strings and one-dimensional arrays. The table is flat; quote names that contain dots.

```toml
[mint.const]
default_voltage = 3.3
fw_name = "BootloaderV2"
ip_octets = [192, 168, 1, 10]
```

Every block also exposes `<block>.start_address` and `<block>.length` as consts with its header values. A `[mint.const]` key with one of those names is rejected.

## Fields

Each key in `[<block>.data]` is a field path. For a scalar or array, a type string is shorthand for a table containing just `type`. Both forms look up the exact dotted path relative to the block. For example, `device.version` reads the flat JSON key `"device.version"` or the Excel row of that name. Use the table form for a field named `type` to distinguish it from a type declaration.

```toml
[config.data]
device.version = "u16"
gain = { type = "f32", default = 1.0 }
serial = { type = "u32", name = "SerialNumber" }
coefficients = { type = "f32[8]", default = [1.0, 0.0] }
magic = { type = "u32", value = 0xCAFE }
```

`value` fixes the field and disables lookup, even if `name` or `default` is present. Otherwise `name` replaces the path as the lookup key. The field uses its own `default` only after [variant lookup](sources.md#variants) finds no value or when building without a data source. An input with no default is required. Fields sharing a key can have different defaults.

Choose at most one of `value`, `const`, `bitmap`, `ref`, `checksum` or `fingerprint`. Only ordinary inputs and fixed `value` fields accept `name` and `default`.

| Key | Meaning |
| --- | --- |
| `type` | Required storage type including any array dimensions |
| `value` | Literal scalar, boolean, string or one-dimensional array |
| `const` | Name of a const |
| `name` | Data-source lookup key, matched exactly and case-sensitively |
| `bind` | Per-member inputs for a [named record](#named-records) |
| `bind_columns` | One named input array per scalar member of a [record array](#arrays-of-records) |
| `default` | Fallback for the whole input, with the field's shape and conversion rules |
| `bitmap` | Bit fields packed into one integer |
| `ref` | Address of a field in the same block, or a literal address; an array makes a reflist |
| `checksum` | Name of a `[mint.checksum.<name>]` configuration |
| `fingerprint` | `true` for this block's ABI fingerprint, or the name of another block in the file |
| `exact_size` | Require an array or string to fill its declared capacity. Defaults to `false` |

### Types

Append one or two positive decimal dimensions to a scalar type. For example, `samples = "f32[8]"` holds eight elements and `grid = "i16[2][3]"` holds two rows of three. A single-element array such as `u8[1]` still expects an array or string.

`exact_size` controls length independently of the numeric conversion mode. Oversized inputs always fail.

- Integers: `u8`, `u16`, `u32`, `u64`, `i8`, `i16`, `i32`, `i64` (signed values are two's complement).
- Floats: `f32`, `f64` (IEEE 754).
- Binary fixed point: `qI.F` is signed with total width `1 + I + F`; `uqI.F` is unsigned with total width `I + F`. The width must be 8, 16, 32 or 64 bits and the field is stored, aligned and byte-ordered like the integer of that width. For example `q0.15` and `uq8.8` are 16-bit and `q15.16` is 32-bit.

Booleans are stored in integer types as 1 or 0.

### Named records

Declare a shared C struct once under `[mint.types.<name>]`. Use a C identifier distinct from Mint's scalar types and the standard C typedefs in `<stdint.h>` and `<stddef.h>`. Member order determines storage.

Members may be scalars, scalar arrays, other named records or one-dimensional arrays of records. Scalars and scalar arrays can declare defaults. Scalar arrays also accept `exact_size`. Put input names and fixed values in the instance binding. Keep refs, bitmaps, checksums and fingerprints outside named records.

```toml
[mint.types.calibration_t]
gain = { type = "f32", default = 1.0 }
offset = "i16"

[config.data]
front = { type = "calibration_t", bind = { gain = "Front gain", offset = "Front offset" } }
rear = { type = "calibration_t", bind = { gain = { name = "CTRL_R.K", default = 2.0 }, offset = { value = -1 } } }
spare = "calibration_t"
```

Mint emits one `calibration_t` typedef. Without `bind`, Mint looks up `spare.gain` and `spare.offset`. With `bind`, supply every member exactly once, in any order. A string supplies the lookup name. A table can set `name`, replace the member's `default` or fix a `value` for that instance.

A record can contain another record declared anywhere in the same file. Bind its members with a nested table. Each member occupies space inside its parent. Mint rejects recursive types and limits nesting to 64 named records.

```toml
[mint.types.axle_t]
left = "calibration_t"
right = "calibration_t"

[config.data.axle]
type = "axle_t"

[config.data.axle.bind]
left = { gain = "Left gain", offset = "Left offset" }
right = { gain = "Right gain", offset = "Right offset" }
```

#### Arrays of records

Use `bind` with one complete table per element when each value has its own input name.

```toml
[config.data]
channels = { type = "calibration_t[2]", bind = [
    { gain = "Front gain", offset = "Front offset" },
    { gain = "Rear gain",  offset = "Rear offset" },
] }
```

The record count is exact. Even `calibration_t[1]` takes one table inside `bind = [...]`. A nested record array uses an array of tables under its member name.

For longer mappings, TOML's array of tables lets each row occupy a section. This example uses the `axle_t` type above.

```toml
[config.data.axles]
type = "axle_t[2]"

[[config.data.axles.bind]]
left  = { gain = "Front left gain",  offset = "Front left offset" }
right = { gain = "Front right gain", offset = "Front right offset" }

[[config.data.axles.bind]]
left  = { gain = "Rear left gain",  offset = "Rear left offset" }
right = { gain = "Rear right gain", offset = "Rear right offset" }
```

Use `bind_columns` when the source supplies one array per member. It requires a record array with only scalar members. Choose either `bind` or `bind_columns` for an instance.

```toml
[config.data]
channels = { type = "calibration_t[2]", bind_columns = { gain = "Gains", offset = "Offsets" } }
```

Mint pairs `Gains[i]` with `Offsets[i]` and stores the records consecutively, including each record's alignment padding. Each supplied array must have exactly two values here. If an entire column is missing, the member's default applies to every record. A missing column without a default fails the build.

With no binding key, `channels = "calibration_t[2]"` reads flat keys such as `channels[0].gain`. Mint only reads columns when you specify `bind_columns`. References use the same zero-based paths with all three forms. The applied-values report contains an array of objects.

### Value conversion

Mint converts inputs, defaults and literals when it builds a block. All modes reject non-finite numbers. Fixed-point storage rounds `value * 2^F` to the nearest integer, with ties going to the even integer.

- **Checked** is the default in Mint 3. It checks bounds before rounding and requires whole numbers for integers and bitmap fields. Floating-point and fixed-point fields can round, including when the input is a large integer.
- **`--strict`** also requires exact representation of the parsed number. This includes fixed-point fields.
- **`--lenient`** saturates out-of-range values and truncates fractional inputs toward zero for integers and bitmap fields.

| Input and field type | Checked | `--strict` | `--lenient` |
| --- | --- | --- | --- |
| `1.5` into `u8` | error | error | `1` |
| `300` into `u8` | error | error | `255` |
| `10` into 3 unsigned bits | error | error | `7` |
| `-0.001` into `uq8.8` | error | error | `0` |
| `1.3` into `uq8.8` | `1.30078125` | error | `1.30078125` |
| `1.5` into `uq8.8` | `1.5` | `1.5` | `1.5` |
| `3.3` into `f32` | nearest `f32` | error | nearest `f32` |
| `16777217` into `f32` | `16777216` | error | `16777216` |
| `1e39` into `f32` | error | error | `f32::MAX` |

For floating-point inputs, strictness starts with the parsed `f64`. For example, a browser can send `JSON.stringify(Math.fround(3.3))` to supply the exact `f32` value. Mint accepts that number in strict mode. It cannot detect precision lost before conversion, such as an integer rounded by JavaScript.

### Values, consts and data-source lookups

| Source | Shape | Type |
| --- | --- | --- |
| Input, default, value or const | Scalar or boolean | `T` |
| Input, default, value or const | String | `u8[N]` or `u16[N]` |
| Input, default, value or const | Array | `T[N]` |
| Input or default | Matrix | `T[rows][cols]` |

Unused elements and rows take the block's padding byte unless `exact_size = true` requires a full input. Literal and const arrays accept numbers and booleans. Use a string value for text stored in a `u8` or `u16` array.

Each supplied matrix row must have exactly `cols` columns. For example, `type = "i16[2][2]", default = [[1, 2]]` pads the second row.

Strings are stored as their UTF-8 bytes, one byte per element, zero-extended to the element width in ABI byte order. Allow one element per UTF-8 byte. Mint adds no terminator. On C28x use `u16[N]`, which stores one byte per 16-bit word.

```toml
[block.data]
device.id = { value = 0x1234, type = "u32" }
gain = { value = 1.5, type = "uq8.8" }
voltage = { const = "default_voltage", type = "f32" }
base = { const = "block.start_address", type = "u32" }
message = { value = "Hello", type = "u8[16]" }
device.name = { name = "DeviceName", type = "u8[16]" }
coefficients = { name = "Coefficients", type = "f32[4]" }
matrix = { name = "Matrix", type = "i16[2][2]", exact_size = true }
```

### Bitmaps

A bitmap packs sub-fields into one integer field, least significant bit first. Each element has `bits` (at least 1) and exactly one of `name` or `value`. The `bits` must add up to the type's width. The storage type must be a scalar integer. Sub-field values use the signedness of the field type.

```toml
flags = { type = "u16", bitmap = [
    { bits = 1, name = "EnableDebug" },
    { bits = 3, value = 0 },
    { bits = 4, name = "RegionCode" },
    { bits = 8, value = 0 },
] }
```

### Refs

A ref stores an absolute address in a `u16`, `u32` or `u64` field, and every address must fit that type.

- A string target is a field path in the same block, rooted at `<block>.data`. It can name a leaf or a branch (the branch's aligned start) and can point forwards or backwards. It is stored as `start_address + offset_octets / address_unit_octets`. Cross-block paths are not supported.
- An unsigned integer target is stored as written, already in target address units (on C28x a word address). Use `0` for a null address. mint cannot check, rebase or fingerprint what a nonzero literal points at.
- A scalar ref takes one target. A reflist uses a one-dimensional array type and can mix paths and literal addresses. Missing entries use zero addresses regardless of the padding byte. Set `exact_size = true` to require a full list.
- Conversion modes do not affect refs. The `--export-json` report lists a scalar ref's address and a reflist's supplied addresses, without zero fill.

```toml
table.entries = { name = "TableEntries", type = "u16[32]" }
table.count = { name = "TableCount", type = "u16" }
table_ptr = { ref = "table", type = "u32" }
peripheral = { ref = 0x40001000, type = "u32" }
ptrs = { ref = ["table", 0, "table.count", 0x40001000], type = "u32[8]" }
```

### Checksums

A checksum field stores a CRC-32 over the emitted octets from the start of the block up to the field, including alignment padding and earlier checksums. This order also applies on C28x. It requires a scalar `u32` and at least one preceding byte. Each configuration needs all five keys.

```toml
[mint.checksum.crc32]
polynomial = 0x04C11DB7
start = 0xFFFFFFFF   # initial value
xor_out = 0xFFFFFFFF # applied to the final value
ref_in = true        # reflect each input byte
ref_out = true       # reflect the final value before xor_out

[block.data]
version = { value = 1, type = "u32" }
crc = { checksum = "crc32", type = "u32" }
```

Cross-block CRCs and other algorithms belong in a post-processing tool.

### Fingerprint fields

A fingerprint field stores a block's [ABI fingerprint](#abi-fingerprints). It requires a scalar `u64`. `fingerprint = true` names the containing block; a string names another block in the same file, which needs no fingerprint field of its own.

```toml
[config.data]
schema = { fingerprint = true, type = "u64" }

[manifest.data]
config_schema = { fingerprint = "config", type = "u64" }
```

## Validation

`mint build`, `mint header`, `mint layout show` and `mint fingerprint` share layout checks for selected blocks before producing output. Each block's `data` must be a table of fields. Shared checks cover field layout, literal and const shapes and lengths, block length and address units, the output address range, checksum placement and configuration, and ref targets. Errors from these checks name the affected block. A block named only as a fingerprint target is resolved for its shape.

`mint build` validates the selected layouts and checks their allocated ranges for overlap and address-unit compatibility before opening the data source. It checks numeric conversions and data-source values during encoding.

## C header

`mint header` generates C11 from a layout alone. Each block becomes a `<block>_t` typedef. Dotted paths produce inline nested structs. Integer fields use fixed-width types from `<stdint.h>`, and `f32` and `f64` use `float` and `double`. Fixed-point fields use the matching integer type with the Mint type in a comment. Bitmap, checksum, ref and fingerprint fields are integers. Firmware must interpret ref values as target addresses.

| Generated macro | Meaning |
| --- | --- |
| `<BLOCK>_START_ADDRESS`, `<BLOCK>_LENGTH` | Start in target units and allocation in octets |
| `<BLOCK>_<PATH>_LEN` | One-dimensional array length |
| `<BLOCK>_<PATH>_ROWS`, `<BLOCK>_<PATH>_COLS` | Matrix dimensions |
| `<BLOCK>_<PATH>_<NAME>_SHIFT`, `<BLOCK>_<PATH>_<NAME>_MASK` | Named bitmap region |
| `<BLOCK>_<PATH>_FINGERPRINT` | Expected value of a fingerprint field |

Compile the header with the target compiler and flags. Its `_Static_assert` checks use `sizeof`, `offsetof` and `CHAR_BIT` to verify struct sizes and field offsets. Mint checks each named type once, then checks where each instance sits in its parent.

When two blocks in a layout share a type, generate one header for both if the same C source file uses them together. Separate headers each define the type, so including both causes a duplicate typedef error. Each type name in a combined header must refer to one shared declaration. Avoid type and field names that the included headers define as macros, such as `NULL` and `INT_MAX`.

```sh
mint header layout.toml#encoder layout.toml#drive -o controls.h
```

The C assertions check struct sizes and offsets. When firmware reads generated flash bytes through native C fields, the block's byte order must match the target. To read a block with a different byte order, decode its fields explicitly.

Macro names are the block name and field path in upper snake case, so `flags` sub-field `EnableDebug` in block `config` becomes `CONFIG_FLAGS_ENABLE_DEBUG_SHIFT`.

The header includes `<limits.h>`, `<stddef.h>` and `<stdint.h>` unless `[mint.header].includes` replaces the list:

```toml
[mint.header]
includes = ['"platform/types.h"', '<limits.h>', '<stddef.h>']
```

Each entry keeps its quotes or angle brackets, names a non-empty header without control characters, backslashes or nested delimiters, and is passed to the compiler unchanged. `includes = []` emits none. The included headers must still provide the fixed-width types, `CHAR_BIT`, `offsetof` and integer constant macros such as `UINT64_C` that the header uses. Includes do not affect binary output or fingerprints.

Beyond [validation](#validation), header generation rejects block or macro names that collide once converted to upper snake case, fields named `CHAR_BIT` or matching a generated macro, blocks from layouts with incompatible ABI layout rules or addressable-unit widths, and differing include lists. Nothing is written unless the whole header renders.

## ABI fingerprints

Firmware can compare the 64-bit fingerprint against the expected block shape. It covers byte order, address-unit width, aggregate structure, field offsets, scalar types (including fixed-point scaling), storage sizes, alignment, array dimensions and strides, and bitmap widths.

- A named record has the same fingerprint as an equivalent inline structure. A record array contributes its count, stride and element shape.
- A path ref contributes its target's offset in address units, size, alignment and kind (branch or leaf). Each literal address or unused reflist slot contributes only a marker.
- A fingerprint field contributes as an ordinary `u64`. A block can store its own fingerprint and two blocks can reference each other.

The ABI profile name, block and field names, input bindings, defaults, values, `exact_size`, block addresses, `length` and padding byte are excluded. Swapping two plain `u16` fields can leave the fingerprint unchanged while exchanging their meanings. Check offsets and applied values when migrating a layout. Keep saved inputs with the firmware revision that defines their names.
