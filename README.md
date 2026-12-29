# mint

Mint turns a TOML layout and optional JSON or Excel inputs into Intel HEX or Motorola S-records. It generates a matching C11 header and a 64-bit ABI fingerprint for each flash block.

## Install

This branch documents Mint 3. To run the CLI from this checkout, use `cargo install --locked --path crates/mint-cli`. For the latest published release, use `cargo install --locked mint-cli`. Run `mint skill layout` for the reference that matches your binary.

## Build a block

Save this as `layout.toml`. Firmware uses the field `limit`, and the data source calls it `Voltage limit`.

```toml
[mint]
abi = "generic-le"

[config.header]
start_address = 0x8000
length = 0x100

[config.data]
schema = { fingerprint = true, type = "u64" }
limit = { type = "u16", name = "Voltage limit", default = 24 }
```

```sh
mint layout show layout.toml
mint header layout.toml -o config.h
mint build layout.toml -o default.hex
mint build layout.toml --json '{"User":{"Voltage limit":48}}' --variants User \
  -o user.hex --export-json applied.json --stats
```

Both images use the same `config_t` layout. The first stores 24 and the second stores 48. Look for `limit` under `layout.toml` → `config` in `applied.json`.

For a larger example, run this from the repository root. The [example files](https://github.com/tomrford/mint/tree/main/doc/examples) include the generated header, an Excel workbook with multiple variants and a layout with two blocks.

```sh
mint build doc/examples/block.toml --xlsx doc/examples/data.xlsx --variants Debug/Default --stats
```

## Rust library

Add the published library with `cargo add mint-core`. Excel is opt-in with `--features excel` and always available in the CLI. To try the API from this checkout, run `cargo run --locked -p mint-core --example in_memory`.

The [in-memory example](https://github.com/tomrford/mint/blob/main/crates/mint-core/examples/in_memory.rs) uses `Layout::parse` and `Layout::prepare` once, then inspects inputs, generates a C header and rebuilds with different JSON values. It runs on native Rust and `wasm32-unknown-unknown`.

## Reference

| Topic | In the CLI |
| --- | --- |
| [Layout files and ABI rules](https://github.com/tomrford/mint/blob/main/crates/mint-cli/doc/layout.md) | `mint skill layout` |
| [Excel, JSON and variant fallback](https://github.com/tomrford/mint/blob/main/crates/mint-cli/doc/sources.md) | `mint skill sources` |
| [Commands and build integration](https://github.com/tomrford/mint/blob/main/crates/mint-cli/doc/cli.md) | `mint skill cli` |

`mint skill` prints the guide for coding agents. For older projects, see [upgrading from v1 to v2](https://github.com/tomrford/mint/blob/main/doc/migration-v2.md).
