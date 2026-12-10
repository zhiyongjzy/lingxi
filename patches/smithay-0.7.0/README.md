# Smithay 0.7.0 + reviewed session-lock patch

The repository stores a unified diff, not a complete third-party source tree.
The base is the official published `smithay-0.7.0.crate`, SHA-256
`740cea6927892bc182d5bf70c8f79806c8bc9f68f2fb96e55a30be171b63af98`.
The original MIT license and package files remain in the generated dependency.

Cargo's `[patch.crates-io]` replaces a dependency source; it does not apply a
`.patch` file to a registry package. `scripts/prepare-smithay.py` verifies the
archive, extracts it into an isolated staging directory, applies
`session-lock.patch` with zero fuzz, verifies the complete resulting tree, and
publishes `.build-deps/smithay-0.7.0`. Cargo compiles that generated local source.
`.build-deps` is ignored by Git. The global Cargo cache is never edited.

## Build

Use the existing Python 3, GNU patch and Rust build environment:

```sh
python3 scripts/cargo.py build --locked --release
python3 scripts/cargo.py test --locked
```

The wrapper prepares the source before Cargo resolves dependencies. It holds a
shared source lock throughout Cargo execution so another preparation cannot
replace the source during compilation. Prepared source is reused without
changing timestamps when the patch fingerprint and files remain valid.

Ordinary Cargo works after one explicit preparation:

```sh
python3 scripts/prepare-smithay.py --offline
cargo build --offline --locked --release
```

Offline preparation reads a checksum-matching archive from the project cache or
`$CARGO_HOME/registry/cache`. To supply an archive from another build machine:

```sh
python3 scripts/prepare-smithay.py --offline --crate /path/to/smithay-0.7.0.crate
```

`LINGXI_SMITHAY_CRATE` supplies the same override to the wrapper. If no archive
is available, online preparation downloads the exact official version and
verifies its checksum; `--offline` and `CARGO_NET_OFFLINE=true` prevent downloads.
Nothing is installed.

A fresh checkout requires the wrapper or preparation step. Without generated
source, ordinary Cargo fails resolving the mandatory path override. It cannot
silently fall back to the unsafe registry session-lock implementation.
`build.rs` also performs read-only offline verification and rejects stale or
edited generated source before building Lingxi. It never modifies dependencies
after Cargo has resolved or compiled them. Use the wrapper for concurrent builds;
do not run a separate preparation alongside an ordinary Cargo build.

Do not edit `.build-deps` as the maintained copy or format third-party code with
`cargo fmt --all`. The generated source can always be recreated from the archive
and reviewed diff. The unchanged upstream compilation warnings remain visible
because Cargo uses a local path dependency; warning cleanup is outside this patch.

## What was backported, and what was excluded

The upstream comparison was pinned on 2026-12-10 to
[`18f064c`](https://github.com/Smithay/smithay/tree/18f064c34da9d5d4aa32f0ba44408e5934f2475c).
Its package manifest still says 0.7.0, but its APIs have diverged from the published
crate. This patch is an adaptation to released 0.7, not a raw diff of all master
changes. Only `src/wayland/session_lock/{mod,lock,surface}.rs` change.

| Behavior | Current upstream | Patch applied to released 0.7 |
| --- | --- | --- |
| Exact successful lock owns unlock permission | Fixed by [PR #2127](https://github.com/Smithay/smithay/pull/2127) | Backport resource identity and invalid-unlock return |
| Lock disconnect and replacement responsibility | Defunct owner state; compositor decides recovery | Backport defunct state and preserve Lingxi's supervised takeover |
| Rejected/destroyed objects and per-lock output state | Per-instance state and inactive markers | Adapt markers and reject late callbacks |
| Two wl_output aliases for the same canonical Output | Still compares wl_output bindings | Local canonical Output identity fix |
| Destroying a lock role releases output occupancy | [Issue #2315](https://github.com/Smithay/smithay/issues/2315) remains open | Local weak-role occupancy map and destruction cleanup |
| Destroyed role remains “alive” while wl_surface lives | Upstream alive checks wl_surface | Check both resources; stop specific dead-role hooks |
| Dispatch2, newer cached-state API, edition/MSRV and backend changes | Present on master | Excluded; keep existing Dispatch, DRM and rendering APIs |

The upstream ownership fix was merged at
`fea33c8f163a8bf820f1ce97947fbff44747e55d`. Local lifetime corrections and the
output accessor are separately identified above. `manifest.json` pins the base,
upstream references, patch bytes and the three resulting file hashes. Every
other generated file must remain identical to the original archive. The original
`.cargo_vcs_info.json` identifies the upstream crate, not the patched tree.

## Maintain and verify

Make changes in a separate copy of the prepared 0.7 source, then regenerate the
diff and result hashes explicitly:

```sh
cp -a .build-deps/smithay-0.7.0 /path/to/edited-smithay
# Edit only the three session-lock files in that copy.
python3 scripts/prepare-smithay.py --offline --update-from /path/to/edited-smithay
git diff -- patches/smithay-0.7.0
python3 scripts/prepare-smithay.py --offline
python3 -m unittest discover -s tests -p test_smithay_patch.py -v
python3 scripts/cargo.py test --offline --locked -- --include-ignored --test-threads=1
```

The explicit update command verifies all other package files remain unchanged.
Normal builds never rewrite the maintained patch. A new patch fingerprint is
always applied to the original archive before publication, including when a
warm cache already contains the expected result. Failed preparation preserves
the previous complete source and still fails the requested build.

Protocol/GPU/recovery regressions remain in
`src/compositor/session_lock_tests.rs`. Supply the existing Firefox and Feibai
test binaries as documented in [SESSION-LOCK.md](../../SESSION-LOCK.md).
When a suitable published Smithay version includes the necessary behavior,
remove this mechanism after the same regressions pass.

## Validation recorded on 2026-12-10

- Fresh checkout without prepared source: Cargo refuses the missing path override.
- Preparation from the existing official crate cache and ordinary source verification pass.
- 14 integrity/failure/concurrency tests pass, including offline environment handling.
- All 195 Rust regressions pass, including ignored GPU, Firefox and Feibai tests.
- The native build.rs verifier refuses stale preparation state and accepts restored state.
- Formatting, Clippy correctness/suspicious checks and release compilation pass.
- Real hyprlock 0.9.7 and swaylock 1.8.6 pass isolated GPU lock/recovery/unlock tests.
  Their test unlock uses SIGUSR1; it does not validate a password or physical session.

The generated Rust source is byte-identical to the previously validated patched
dependency. The original package additionally includes its own Cargo.lock, which
does not determine Lingxi's dependency resolution. N100 validation artifacts are
under `/home/jzy/code/lingxi-smithay-patches-validation-20261210`.
The release binary built in the patch candidate has SHA-256
`889ee202209817a1bfe0b741fd5e50e05a17981c0862348e380db8140ed63e14`.
