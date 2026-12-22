# Private Linux headless staging

This is an offline directory for an operator's own Linux server-and-bot review. It is not an installer, a published release, a native game kit, or a dependency-license audit. The directory contains the repository's LICENSE and LEGAL.md and a source commit reference; keep the corresponding checkout and locked build inputs. It contains no game, launcher, credentials, resources, or user configuration. It does not promise portability to a different Linux host.

## Stage and check

From the trusted SixM checkout, build both binaries together with `cargo build --release --locked --offline -p revived-server -p revived-bot` or use an explicitly trusted matching pair. Record the exact source commit and the SHA-256 of both binary files and Cargo.lock from the trusted build. Cargo may hard-link binaries inside its target directory. If so, copy both unchanged into a fresh private input directory (for example, with `install -m 700`), verify that the copies match the trusted build hashes, and pass the copies as SERVER and BOT. The tool measures Cargo.lock in the staging checkout and checks both supplied binary hashes while copying. The commit is operator-supplied; neither the commit field nor the hashes authenticate origin or prove the binaries came from that source.

```sh
python3 tools/sixm/Stage-Headless.py stage "$NEW_DIR" \
  --server "$SERVER" --server-sha256 "$SERVER_SHA256" \
  --bot "$BOT" --bot-sha256 "$BOT_SHA256" \
  --source-commit "$SOURCE_COMMIT" --lock-sha256 "$LOCK_SHA256"

# From any working directory, with the script in the trusted checkout:
python3 "$CHECKOUT/tools/sixm/Stage-Headless.py" check "$NEW_DIR" \
  --manifest-sha256 "$EXPECTED_MANIFEST_SHA256"
```

Use stable, operator-controlled source and parent directories with no concurrent modifications. The new directory must not exist; no existing destination is replaced. The exact flat allowlist rejects unexpected or missing entries, symlinks, multiply linked files, incorrect modes and checksums. Each binary is limited to 128 MiB, each other file to 1 MiB, and the total to 262 MiB. The private directory and binaries are owner-only (0700); data files are 0600. The complete manifest is written last and verified before success is printed. This is not power-loss recovery or protection against another process editing these paths. A check does not execute any staged content. Without an independently trusted manifest digest it checks consistency, not trust.

## Restore a previously staged kit

Restore an older, already staged kit without rebuilding it or reading the
current checkout's Cargo.lock, sample, legal files or guide. Use the 64-digit
lowercase manifest hash independently recorded for that kit:

```text
python3 tools/sixm/Stage-Headless.py restore OLD_KIT NEW_DIRECTORY \
  --manifest-sha256 EXPECTED_MANIFEST_SHA256
```

The tool accepts only the existing exact kit layout and bounds. It checks the
source against the expected digest, copies only the named kit files and
rechecks the private destination before reporting success. The destination
must be new, outside the source kit, in an existing trusted parent; nothing is
overwritten or executed. Use stable, alias-free directories under your control
without concurrent edits. A process interruption may leave an incomplete
destination; verify before use. This does not restore user configuration or
state, verify authenticity, or guarantee crash-atomic publication.

## Optional local-only review

Only run binaries and the original sample you trust. Start in the staged directory, not the checkout. The supplied config explicitly binds IPv4 localhost on an OS-assigned UDP port and turns off registration, assets, health, dashboard and HTTP. Do not use it for a remote deployment.

```sh
./sixm-server --config loopback.toml
# From a second terminal in the same staged directory, set PORT to the printed UDP port:
./revived-bot --server "127.0.0.1:$PORT" --local-bind 127.0.0.1 --name staging-smoke --seconds 2
# Then type quit in the server console.
```

Look for the bot joining, a normal disconnect, and both programs exiting successfully. The directory verifier is separate from this smoke. Do not reuse a run directory as a pristine stage if the runtime created extra files.

To verify the staging workflow itself, run
`python3 tools/sixm/Test-HeadlessStaging.py "$SERVER" "$BOT" "$SOURCE_COMMIT"`
with Python 3.11 or newer and your trusted, matching protocol-8 pair. It uses a
disposable directory outside the checkout and runs only the local sample.
