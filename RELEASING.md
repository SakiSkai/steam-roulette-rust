# Releasing Steam Roulette

Everything about shipping this project is automated. Nobody edits a version number by
hand except `release-please` (and, for the very first tag, a human bootstrap).

## The one rule

**`Cargo.toml` `[package] version` is the single source of truth.**

| Consumer | Where the version comes from |
| --- | --- |
| `Cargo.lock` | cargo, on the next build after the bump |
| exe Windows version resource (`FileVersion`) | `build.rs` → `env!("CARGO_PKG_VERSION")` |
| in-app `VERSION` / About window | `src/main.rs` → `env!("SGT_VERSION")` emitted by `build.rs` |
| release tag | `release-please` (from Conventional Commits) |
| artifact filename `SteamRouletteRust_<version>.exe` | the tag / `release-please` output |
| `CHANGELOG.md` | `release-please` |
| `.release-please-manifest.json` | `release-please` |

There is deliberately no second place to update. If you find a workflow that
"derives" a version, it derives it from one of the rows above.

## Workflows

| Workflow | Trigger | What it does |
| --- | --- | --- |
| [`.github/workflows/ci.yml`](.github/workflows/ci.yml) | push/PR to `main` | `cargo fmt --check`, `clippy -D warnings`, `cargo test`; builds an optimized dev artifact `SteamRouletteRust_<version>-dev-<sha7>.exe` (14-day retention, never a release). Queues concurrent runs instead of cancelling them. |
| [`.github/workflows/release-please.yml`](.github/workflows/release-please.yml) | push to `main` | Maintains the release PR. When the release PR is **merged**, the same run builds the exe from the new tag, checks it, uploads `*.exe` + `*.exe.sha256`, and attests build provenance. |
| [`.github/workflows/release.yml`](.github/workflows/release.yml) | push of a human-made tag `vMAJOR.MINOR.PATCH` | Builds from the tag, cross-checks tag ↔ `Cargo.toml` ↔ exe `FileVersion`, creates/updates the GitHub Release, uploads assets, attests. Used for the `v0.1.0` bootstrap and any manual tag. |
| [`.github/workflows/rebuild-release-assets.yml`](.github/workflows/rebuild-release-assets.yml) | manual (`workflow_dispatch`) | Recovery: rebuilds and re-uploads assets for an existing `vX.Y.Z` tag. |
| [`.github/workflows/benchmark-size.yml`](.github/workflows/benchmark-size.yml) | manual (`workflow_dispatch`) | Benchmarks several `[profile.release]` configurations on real GitHub runners via `CARGO_PROFILE_RELEASE_*` overrides, and writes a size/build-time ranking to the run summary. |

### Why the release build lives inside `release-please.yml`

Tags and releases created with the default `GITHUB_TOKEN` **do not** trigger other
workflows (GitHub's recursion guard). So the asset build cannot be a separate
`on: push: tags:` workflow for the release-please path — it has to happen in the
same run, gated on `needs.release-please.outputs.release_created == 'true'`.
`release.yml` exists for human-pushed tags only.

## Cutting a release

1. Merge work to `main` using Conventional Commits:
   - `feat: …` → minor
   - `fix:`, `perf:`, `refactor:` → patch
   - `feat!: …` or a `BREAKING CHANGE:` footer → major
   - `chore:`, `ci:`, `docs:`, `test:` → no release on their own
2. `release-please` opens/updates the **"chore(main): release X.Y.Z"** PR, which
   rewrites `Cargo.toml`, `Cargo.lock`, `CHANGELOG.md` and
   `.release-please-manifest.json`.
3. Merge that PR. The workflow run that lands on `main` then:
   - checks out the new `vX.Y.Z` tag,
   - builds with `cargo build --release --locked`,
   - fails if the exe's `FileVersion` digits ≠ the released version,
   - fails if the tag doesn't point at the checked-out commit,
   - uploads `SteamRouletteRust_X.Y.Z.exe` and its `.sha256`,
   - attests build provenance and re-downloads the exe to verify the checksum.
4. Done. Users get the new version from the release page / `latest`.

## First release (bootstrap)

`v0.1.0` is cut by pushing the tag by hand, which exercises `release.yml`:

```powershell
git tag -a v0.1.0 -m "v0.1.0"
git push origin v0.1.0
```

After that, `release-please` owns versioning; the manifest starts at `0.1.0`.

## Cleaning up legacy history

The pre-semver history used unnumbered `build-<N>` releases and `v0.1.0.<build>`
exe versions. Those are removed once, then never come back:

```powershell
# releases + their tags
gh release list --limit 200
# remove remote tags
git push origin --delete build-22 build-23 # ... etc
git tag -l 'build-*' | ForEach-Object { git tag -d $_ }
git push origin --delete 'v0.1.0.11' # ... etc (or a loop)
```

## Choosing the release profile

Run the **Benchmark binary size** workflow with the `configs` JSON you want to
compare (default: `opt-level` `z`/`1`/`3` × `fat`/`thin` LTO). Each leg builds with
`CARGO_PROFILE_RELEASE_*` overrides only — nothing is committed by the benchmark.
Read the size ranking off the run summary, put the winner in `Cargo.toml`
`[profile.release]`, and confirm locally with `cargo build --release --locked`.

Only keys Cargo actually supports go in the profile (`opt-level`, `lto`,
`codegen-units`, `panic`, `strip`, …). Keys Cargo does not know are rejected by
`cargo build`, so nothing speculative belongs there.

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| Release exists but has no assets | Run **Rebuild release assets** with the tag name. |
| `exe FileVersion … != released version` | The tag was pushed at a commit whose `Cargo.toml` differs — re-tag the right commit, or let release-please cut the tag. |
| release-please keeps bumping unexpectedly | A `feat:`/`fix:` commit landed on `main`. That is by design; use `chore:`/`ci:`/`docs:` for non-release changes. |
| Attestation verify fails | Confirm you pass the workflow that built *that* artifact (`release-please.yml` vs `release.yml`), and that you verified the file whose `.sha256` matches. |