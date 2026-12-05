# Migrating to v2

Mint v2 makes layout and command syntax explicit and treats the emitted binary as an ABI artefact. Update automation and regenerate every output before deploying v2.

## Required changes

- Replace `[mint].endianness = "little"` with `abi = "generic-le"`, or `"big"` with `"generic-be"`. Use a target profile such as `arm-aapcs32-le` when its layout rules apply. `mint abi list` and `mint abi show ABI` report the supported rules.
- Replace `--versions` with `--variants`. The `-v` short form remains available, and slash-separated fallback order is unchanged.
- Add the required `build` subcommand to build invocations.
- Convert YAML layouts to TOML. Layout files must have a `.toml` extension; JSON remains supported as a data source, not as a layout format.

Before (v1):

```toml
[mint]
endianness = "little"
[config.header]
start_address = 0x8000
length = 0x100
[config.data]
version = { name = "Version", type = "u16" }
```

```bash
mint config.toml --xlsx data.xlsx --versions Default
```

After (v2):

```toml
[mint]
abi = "generic-le"
[config.header]
start_address = 0x8000
length = 0x100
[config.data]
version = { name = "Version", type = "u16" }
```

```bash
mint build config.toml --xlsx data.xlsx --variants Default
```

## Binary compatibility and new tools

V2 aligns each nested aggregate to its strictest child and adds tail padding to nested and root aggregates (TriCore and C28x also raise aggregates larger than one octet to at least 2-octet alignment). These rules can change field offsets, refs, checksum inputs, reserved sizes, and emitted bytes. Select the target ABI, regenerate all binaries and headers, compile the generated header with the target compiler, and validate the result before flashing.

V2 adds `mint header`, `mint fingerprint`, `mint abi`, fixed-point types, and `ref` / `fingerprint` fields; see [`crates/mint-cli/doc/layout.md`](../crates/mint-cli/doc/layout.md) for the reference.

V2 provides no compatibility aliases for removed forms. Invocations without `build`, `--versions`, `[mint].endianness`, YAML layouts, unknown configuration keys, and invalid or ambiguous field-source combinations are rejected instead of being accepted or inferred.
