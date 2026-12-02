# Build

## Requirements

- Rust installed with rustup. The repository selects the release compiler from [rust-toolchain](rust-toolchain).
- Cargo
- `cmake` (builds the vendored RandomX C++ library)
- `pkg-config` (Tauri desktop crate native dependencies)

## Building

```bash
cargo build --release
```

## Minimum Rust version

The locked workspace supports Rust 1.93.1. To check every workspace crate,
including its test, example and benchmark targets on your platform, use the following commands.

```bash
rustup toolchain install 1.93.1 --profile minimal
cargo +1.93.1 check --locked --workspace --all-targets
```

Use the nightly pinned in the release checkout when rebuilding release artifacts.

## Testing

```bash
cargo test
```

## Development

For development builds without optimizations:

```bash
cargo build
```

### IDE Support

An example workspace configuration for Rust Analyzer:

```json
{
    "rust-analyzer.checkOnSave.overrideCommand": [
        "cargo", "check", "--workspace", "--message-format=json", "--all-targets"
    ]
}
```
