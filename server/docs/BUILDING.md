# Building vibe-server

## Architecture

The C library (ggml) and the vibe-server binary are built separately:

1. **`libs/`** holds everything that determines the libraries: `libs/ggml-version` (the ggml release tag), `libs/patches/` (fixes ggml has not taken yet), and `libs/libs.chore` (the build recipe). Every task reads the tag from there.
2. **`chore build-libs`** clones ggml at that tag, applies the patches, builds the static libraries for the current platform, and packages them; **`chore upload-libs`** does that and uploads the archive to the GitHub release tagged `libraries-ggml-{tag}-r{revision}`, with the revision from `libs/revision` (`chore libs-tag` prints the whole name). Bump the revision in the same commit as any change under `libs/`, and reset it to 1 when the ggml tag moves, so a changed bundle never replaces the one older server tags still link against. The release notes record the git tree hash of `libs/` (`chore libs-id`); `upload-libs` fails when the tag already exists for another tree, which is what a forgotten bump looks like, and refuses uncommitted changes under `libs/`.
3. **`chore fetch-libs`** downloads the prebuilt static libraries for the current platform from the release named by the current `libs/` into `libs/lib/` (ignored by git).
4. **`chore fetch-headers`** fetches the C headers into `libs/include/`, checked into git: they come from the same ggml tag as the libraries, so a header change changes the `libs/` tree like any other input.
5. The binary links against `libs/include/` and `libs/lib/`.

This separation means contributors never need to build ggml locally; they just fetch the libraries.

Tasks live in the `chorefile` at the repository root. `chore list` shows them all.

## Prerequisites

- [Rust](https://www.rust-lang.org/tools/install)
- [chore](https://github.com/getchore/chore)

## Quick start

```bash
chore fetch-headers
chore fetch-libs
cargo build -p vibe-server --release
```

On Windows, the vibe-server binary uses Rust's default MSVC target. The Vulkan loader is opened at runtime, so building and running vibe-server needs no Vulkan SDK; only `chore build-libs` does, for the headers and `glslc`:

```bash
cargo build -p vibe-server --release
```

The library workflow also builds a `windows-amd64-gnu` ggml bundle for compatibility (`VIBE_SERVER_WINDOWS_LIB_FLAVOR=gnu`), but release binaries use `windows-amd64-msvc`.

### Three CPU backends on x86_64

AVX2 is compiled into every ggml CPU kernel, so one build cannot serve a CPU without it. On x86_64 the bundle carries the CPU backend three times, `ggml-cpu-hsw` (AVX2, FMA, BMI2), `ggml-cpu-x64` (AVX baseline) and `ggml-cpu-sse` (SSE4.2, for CPUs with no AVX such as Atom-class Pentiums and Celerons), with every symbol suffixed so all three link into the one binary. `ggml-rs-sys` defines `ggml_backend_cpu_reg` in Rust and forwards to the build the CPU can run. The suffixing needs `nm` and `objcopy` (`llvm-nm` and `llvm-objcopy` for MSVC), which `chore build-libs` runs (`stage-cpu-variant` in `libs/libs.chore`); `chore fetch-libs` users need nothing extra.

### Patches

`libs/patches/` holds fixes ggml has not taken yet; `chore build-libs` applies every `*.patch` there after the checkout. Each patch starts with a note saying what it is for and where upstream stands. When a bumped tag already carries a fix, `git apply` fails the build: delete the patch.

## Bumping ggml

1. Update the tag in `libs/ggml-version`
2. Run `chore fetch-headers` and commit the updated headers
3. Set `libs/revision` to 1, commit, then trigger the `Build Server Libs` workflow (or run `chore upload-libs` locally). The same applies to any change under `libs/`, with the revision bumped instead: the bundle for the new tag must exist before a server release can fetch it

## Packaging a release archive

`chore package-release <binary> <darwin|windows> <amd64|arm64> <out.tar.gz|out.zip>` bundles a built `vibe-server` binary with ffmpeg the way the release workflow does.

## Releasing binaries

`Release vibe-server` workflow builds and uploads Rust `vibe-server` binaries for:

- Linux: `amd64`, `arm64`
- macOS: Apple Silicon and Intel
- Windows: `amd64`

On macOS it then checks the finished binary: no weak import outside a short allowlist (an API newer than the deployment target links weakly and crashes at the first call on an older system), a minimum OS no higher than the libraries' 12.0, and no Metal framework in the Intel build, which runs on the CPU.

It also injects the CLI version at build time via environment variables:

```bash
VIBE_SERVER_VERSION=<tag> VIBE_SERVER_COMMIT=<sha> cargo build -p vibe-server --release
```

You can run releases in two ways:

1. Push a tag like `v0.1.0` (workflow trigger: `push tags: v*`)
2. Manual dispatch with input `version` (example: `v0.1.0`)
