# Linux headless server binary repeatability — 2026-12-17

Two serial, locked-offline Linux release-profile builds of `revived-server`
used commit `f05c814316a6326f777573f13b24ab5b8ad7ac2c` (tree
`4eea3188442a43cdfa24bf9e4c3cfcfc97be7ea7`). Before and after both builds,
122 scoped Cargo/build inputs were checked against their Git blob hashes in
each of two distinct absolute source roots. No native client or launcher was
built. Both builds used the same host and offline dependency source cache,
but fresh, distinct Cargo build and target roots, with compiler wrappers
and incremental compilation disabled. No build artifacts were shared.

Toolchains: Linux target `x86_64-unknown-linux-gnu`, rustc 1.100.1
(`20ddd0171`, LLVM 23.1.5), Cargo 1.100.1 (`3acc79c0c`), and
`/usr/bin/cc` (Debian GCC 14.2.0-19). Run the build below once for each
exact source copy. Set `src` to its absolute directory and `target` to its
own absolute, not-yet-created build/target directory. Supply the same
locally cached Rust toolchain and dependency sources to both builds.

```sh
(
  cd "$src" || exit
  remap=$(printf '%s\037%s' "--remap-path-prefix=$src=/sixm-source" \
    "--remap-path-prefix=$target=/sixm-target")
  LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=1797501209 CC=/usr/bin/cc \
    CARGO_INCREMENTAL=0 RUSTC_WRAPPER= RUSTC_WORKSPACE_WRAPPER= \
    CARGO_TARGET_DIR="$target" CARGO_BUILD_BUILD_DIR="$target" \
    CARGO_ENCODED_RUSTFLAGS="$remap" \
    CFLAGS="-ffile-prefix-map=$src=/sixm-source -ffile-prefix-map=$target=/sixm-target" \
    cargo +stable build --target x86_64-unknown-linux-gnu \
      --release --locked --offline -j 2 -p revived-server
)
```

The source timestamp is the pinned commit's timestamp. Both builds exited
0. After setting `first` and `second` to the two built
`x86_64-unknown-linux-gnu/release/revived-server` paths under their respective
target roots, the comparison was:

```sh
stat -c '%s' "$first" "$second"
sha256sum "$first" "$second"
readelf -n "$first"
readelf -n "$second"
cmp -s "$first" "$second"
```

Both ELFs were **9,680,096 bytes**. Both SHA-256 digests were
`2411978e97a984b4b71344ffc4e875c2856d033efdb040515de2c8c8e5c70be4`.
Both GNU build IDs were `ff94c2a0abca785a191965479d8c2edc6d229bc6`.
`cmp` returned 0.

This is byte repeatability across different source and build paths on one
controlled host with explicit normalization. It does not establish cross-host
repeatability, stock-build repeatability without those settings, runtime
behavior, distribution or installation, Windows or gameplay acceptance.
Neither binary was run, packaged, signed or published. No release gate or
score changes.
