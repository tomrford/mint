# Data sources

Input fields and named bitmap regions read from one data source, given with `--xlsx` or `--json` together with `--variants`. The [field declaration](layout.md#fields) determines the lookup key. You can omit the source if every input has a default and there are no named bitmap regions.

## Variants

`--variants Debug/Default` looks each name up in `Debug` first and falls back to `Default`. Every listed variant must exist in the source. In Excel, empty and whitespace-only cells fall through. In JSON, missing keys and `null` fall through. Zero, `false`, empty JSON strings and empty arrays are supplied values.

Fallback applies to a whole input, including an entire array or matrix. When all variants miss, Mint uses the field's `default` if present and reports an error otherwise. A wrong type, invalid length, broken sheet reference or conversion error never triggers fallback.

## Excel

From the repository root, build the example workbook with the `Debug` overrides.

```sh
mint build doc/examples/block.toml --xlsx doc/examples/data.xlsx --variants Debug/Default
```

The main sheet defaults to `Main`. Use `--main-sheet` to choose another. Its header row needs a `Name` column and one column per variant. Each nonblank name and each requested variant header must be unique. The example uses these rows.

| Name | Default | Debug |
| --- | --- | --- |
| DeviceName | A Device | |
| Version | 1006 | |
| EnableDebug | 1 | |
| RegionCode | 5 | |
| Counter | 10 | 11 |
| Coefficients | #DefaultCoefficients | #DebugCoefficients |
| Matrix | #CalibrationMatrix | |

Scalar fields need numeric or boolean cells and string fields need text cells. For array inputs, enter `#` followed by the name of a sheet of values. Mint also treats a leading `#` in a string cell as a sheet reference. Mint skips the header row.

- A one-dimensional array reads the first column down to the first empty cell.
- A two-dimensional array counts header cells up to the first blank to determine its width and reads rows until one is entirely empty. A partly empty row is an error.

For example, `#CalibrationMatrix` reads the two rows below the headers.

| C1 | C2 |
| --- | --- |
| 1 | 0 |
| 2 | 1 |

## JSON

`--json` takes a file path or inline JSON beginning with `{` after leading whitespace. Each variant contains a flat map of input names to values. Use numbers or booleans for scalars, strings or arrays for one-dimensional fields, and arrays of arrays for matrices. A key such as `"channels[0].gain"` is a single literal key, even for a nested field.

Save this as `data.json` to reproduce the workbook build above.

```json
{
  "Default": {
    "DeviceName": "A Device",
    "Version": 1006,
    "EnableDebug": 1,
    "RegionCode": 5,
    "Counter": 10,
    "Coefficients": [1.5, 2.25, 3.5, 4.75],
    "Matrix": [[1, 0], [2, 1]]
  },
  "Debug": {
    "Counter": 11,
    "Coefficients": [8.5, 7.25, 6.5, 5.75]
  }
}
```

```sh
mint build doc/examples/block.toml --json data.json --variants Debug/Default -o debug.hex
```
