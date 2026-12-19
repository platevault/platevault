# Real volume probe tests

Most tests run against the simulated volume (`test-volumes`, `platevault_core::testing::volumes`), so they need no real disk. The `real_volume_*` tests are the exception. They call `RealVolumes` and read the host: `/proc/self/mountinfo`, `/dev/disk/by-uuid`, `/sys` (file system kind) and `statx` on Linux, and the native probe on Windows and macOS.

They are `#[ignore]`d, so `cargo test` and the default `cargo nextest run` skip them. The pool-routed L1+L2 shards therefore never depend on the host's disks.

## Where they run in CI

- `platform-tests.yml`: step "Rust tests (real volume probe)" on Windows and macOS.
- `release-candidate.yml`: job `real-volume-probe` on a hosted `ubuntu-latest` runner. Its result is part of the `release/rc` verdict.

## Run them locally

```sh
cargo nextest run -p platevault_core --lib --run-ignored only -E 'test(real_volume)'
```

The tests assert what holds on any host. A qualified volume validates, and the probe refuses an unqualified one. The mountinfo entry, the UUID link and the sysfs kind agree with the probe. They pass on tmpfs and overlay (where the probe refuses or reports no UUID) as well as on ext4 or XFS. Use a `TMPDIR` on a disk-backed file system to exercise the UUID path.

They also pass with `--features test-volumes`, because they bypass the fake.

## Add one

Name it `real_volume_*` and add `#[ignore = "real volume probe: platform-tests and release-candidate"]`. The filter `test(real_volume)` in both workflows picks it up. They live in the `tests` module of `crates/platevault-core/src/inventory/identity.rs`, because `RealVolumes` and the Linux readers are private to the crate.
