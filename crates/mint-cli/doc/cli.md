# Command line

`mint --help` and `mint <command> --help` list every option. This page covers what the help text cannot show.

## Selecting blocks

`build`, `header`, `fingerprint` and `layout show` take layout selectors. `layout.toml` selects every block in declaration order and `layout.toml#config` selects one. `build` and `header` accept several selectors, which may mix both forms and several files. Mint processes a block once at its first occurrence and groups paths that resolve to the same file.

From `doc/examples` in the repository, select both blocks and generate their shared header.

```sh
mint build block.toml#config block.toml#data --xlsx data.xlsx --variants Default -o firmware.hex
mint header block.toml -o blocks.h
```

## Inspecting a layout

`mint layout show layout.toml config` shows the resolved structure of `config` without loading any values from a data source. Compare `Offset` with the firmware's field offsets from the start of the block. The table uses octets except for `Words`, which gives the same offset in 16-bit words on C28x.

The block length is the allocation. The **reserved** size is the size of the root struct. It includes **field capacity** (storage for every declared element) and **alignment padding** (gaps between fields, struct tails and any gaps between array elements). The remaining allocation is **free space** and does not appear in the output image.

`Size` includes all elements and padding. `Storage` is the size of one scalar and `Stride` is the distance between array elements. `Tail` counts padding after a struct's last member.

## Build output

`mint build` writes every selected block into one file and rejects blocks whose address ranges overlap. It refuses to overwrite an input file or write two outputs to the same path, and warns when the output extension suggests the other format. Data-source options are described in [sources.md](sources.md) (`mint skill sources`).

`--export-json` writes the values each block used, nested by layout file, block and field path. Numeric scalars, arrays, matrices and bitmap fields show the values after [conversion](layout.md#value-conversion). For example, `1.3` stored as `uq8.8` appears as `1.30078125`, and `3.3` stored as `f32` appears as `3.299999952316284`. Generated fields show their computed values.

Keep the original inputs to repeat a build. For example, `limit = { type = "u16", name = "Voltage limit" }` reads `"Voltage limit"` from the selected variant and writes `"limit"` under the block in the report.

Integer fields retain their full precision in the JSON file. A JavaScript reader may round large integers. If a fractional fixed-point value cannot fit exactly in an `f64`, Mint writes it as a decimal string. This can happen when `--lenient` saturates a 64-bit field such as `uq0.64` just below 1.

Bitmap keys use source names or `reserved_<bit offset>_<bits>` for literals. When a key repeats, the later sub-field uses `bits_<bit offset>_<bits>`, with underscores appended as needed to make it unique.

`--stats` shows the space breakdown for the whole build and each block, with address ranges in target units and computed checksums. A build splits field capacity into **data** and **unused capacity**. Data includes defaults, literals and generated values, even when they match the padding byte. Unused capacity counts unfilled array elements, string slots, matrix rows and zero-filled reflist slots. For example, four bytes in a `u8[100]` string leave 96 bytes unused. With `exact_size = true`, the same input fails the length check.

**Space reserved** is the reserved size divided by the allocation. **Utilisation** is the data size divided by the allocation. Build percentages use the sums across all selected blocks.

## Fingerprints in a build system

`mint fingerprint layout.toml#config` prints one 16-character lowercase hexadecimal value. `mint fingerprint layout.toml` prints `<block> <fingerprint>` lines. Stdout holds only those values, diagnostics go to stderr and failures exit non-zero, so the output can be captured directly. For a target named `firmware` in CMake 3.19 or later, track layout changes and pass the result to the compiler.

```cmake
set(LAYOUT "${CMAKE_CURRENT_SOURCE_DIR}/layout.toml")
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${LAYOUT}")

execute_process(
  COMMAND mint fingerprint "${LAYOUT}#config"
  OUTPUT_VARIABLE CONFIG_FINGERPRINT
  OUTPUT_STRIP_TRAILING_WHITESPACE
  COMMAND_ERROR_IS_FATAL ANY
)

target_compile_definitions(
  firmware PRIVATE "EXPECTED_CONFIG_FINGERPRINT=0x${CONFIG_FINGERPRINT}ULL"
)
```

A layout fingerprint field also appears in the generated header as `<BLOCK>_<FIELD>_FINGERPRINT`, which is often simpler when the firmware already includes that header.
