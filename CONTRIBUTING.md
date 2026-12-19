# Contributing

boot4bitch is in an early development stage. Keep changes focused, document platform assumptions, and distinguish implemented behavior from planned behavior.

## Local checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run check
```

Do not run destructive operations against host disks or physical USB devices. Disk writing work must use disposable virtual disk images and include a safety review. Do not claim bootability or physical device compatibility without recorded evidence.

## Code and documentation

- Use English for source, identifiers, comments, and docs.
- Add dependencies only when they provide a clear platform capability.
- Reject unknown or ambiguous device/image configurations safely.
- Do not fabricate download sources, hashes, or test results.
