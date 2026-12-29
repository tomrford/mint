---
name: mint
description: "Guide for mint, which builds Intel HEX or Motorola S-Record flash blocks from TOML layouts and Excel or JSON data, and generates matching C headers and ABI fingerprints. Use it whenever a project uses mint or mint-cli, has TOML layouts describing flash or firmware memory blocks, needs configuration or calibration blocks built from structured data, or wants to replace a hand-written hex generator."
---

# mint

mint turns a declarative TOML layout (one block per C struct stored at a known flash address) and an optional Excel or JSON data source into an Intel HEX or Motorola S-Record file. From the same layout it generates the C header firmware compiles against and a 64-bit fingerprint of each block's ABI, which firmware can use to detect a mismatch in struct shape.

## Reference

Read the relevant page from the installed binary before editing a layout.

- `mint skill layout`: layout syntax, ABI profiles, field types and sources, refs, checksums, validation, generated headers and fingerprints.
- `mint skill sources`: Excel and JSON data sources and variant fallback.
- `mint skill cli`: block selectors, layout inspection, outputs, statistics and build-system integration.
- `mint <command> --help` for options, `mint abi list` for ABI names and `mint abi show ABI` for an ABI's scalar sizes, alignments and address units.

## Workflow

1. **Gather the target facts.** Start with the firmware structs, linker script, memory map and existing CRC routines. Confirm any missing details before writing the layout.
   - the target compiler and ABI, matched to a profile from `mint abi list`;
   - each block's start address and allocated length;
   - the padding byte, usually the erased-flash value `0xFF`;
   - CRC parameters (polynomial, initial value, final XOR, input and output reflection) if blocks carry checksums;
   - the C struct for each block, including any packing attributes;
   - which values are fixed and which vary per build variant, the data source format and the variant names.
2. **Write the layout** from the struct definitions, one block per struct, with fields in declaration order. Use `value` or `const` for fixed data. For inputs, check the field paths against the source keys and specify `name` where they differ. Use `default` only when a missing input is acceptable.
3. **Generate the header** with `mint header layout.toml -o layout.h` and compile it with the target compiler and flags. If a static assertion fails, use `mint layout show layout.toml` to trace field offsets and padding. Prefer replacing the hand-written struct with the generated one so the layout stays the single source.
4. **Build** with `mint build layout.toml --xlsx data.xlsx --variants Default --stats`, adding `--export-json values.json` to inspect the applied values. Check the reported address ranges, space used and checksums against expectations.
5. **Wire it into the firmware build.** Regenerate the header and output when the layout or data changes, and pass the block fingerprint into firmware if it should check stored data at runtime (`mint skill cli` has a CMake example).

## Decisions that go wrong

- **Check packing attributes.** Mint applies the ABI's natural alignment. If firmware uses `__attribute__((packed))`, `#pragma pack` or similar, check the actual field offsets and struct size before assuming the layout fits.
- **Check field order even when fingerprints match.** Two fields with the same storage type can trade places without changing the fingerprint. Compare `mint layout show` with the firmware and check the applied values against the original inputs.
- **Check rounding before flashing.** The default allows floating-point and fixed-point rounding. Use `--strict` for exact conversions or `--lenient` only when saturation and truncation are intentional (see `mint skill layout`).
- **C28x uses 16-bit addressable units.** `start_address` and literal ref addresses are word addresses while `length` is in octets; check `mint abi show ti-c28x-eabi` and `mint skill layout` before authoring C28x layouts.
- **Strings are not NUL-terminated by mint.** Unused string and array elements take the block's padding byte, `0xFF` by default; size the field so the firmware's terminator or length convention holds.
- **Checksums cover only the bytes before them.** Put a checksum field after everything it should protect, normally last.
