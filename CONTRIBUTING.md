# Contributing

## Building

You need Rust with `rustup`. The toolchain is pinned in `rust-toolchain.toml` and installs itself.

```bash
cargo build
```

The crates come from crates.io. No credentials are needed.

The workspace has three packages: `plugin/` is the program, `lan/` the protocol of the devices, and `simulator/` a
device for the tests. See [Architecture](docs/architecture/README.md#structure).

### Packing

`reeve-plugindev`, the tool of the Reeve SDK, packs the plugin. It is a .NET tool and needs the .NET 11 SDK:

```bash
dotnet tool install --global Reeve.PluginDev --version 1.16.0
```

```bash
cargo build --release
mkdir -p build/linux-x64
cp target/release/tuya build/linux-x64/
reeve-plugindev pack --build linux-x64=build/linux-x64 --manifest reeve-plugin.json \
    --out pack-out --version 1.0.0 --unsigned
```

## Testing

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
```

The tests run against simulated devices, so UDP broadcasts must work on the machine and TCP port 6668 must be free.
They need no device and no Reeve backend.

## Things to keep in step

- The `reeve-plugin` crate in `Cargo.toml` and `minSdkVersion` in `reeve-plugin.json` name the same SDK version.
- The `declared` section of `reeve-plugin.json` is written by hand. Its configuration fields match what
  `plugin/src/config.rs` reads.
- `PLUGINDEV_VERSION` in both workflows is the version of the tool that packs the plugin. It is at least the SDK
  version of the plugin.
- The library and the simulator each implement the protocol. A change to it is made twice, never shared.
- `tools/third-party-notices/about.hbs` lists the notices that crates carry only inside source files. When a crate is
  added or moved to another version, search its sources for new ones.
- `executable` in `reeve-plugin.json` is the name of the package in `plugin/`.

## Third-party code

The protocol is written from scratch, and no code is copied. [tinytuya](https://github.com/jasonacox/tinytuya) (MIT)
and [tuya-local](https://github.com/make-all/tuya-local) (MIT) are the references for the protocol and for the data
points. The frames in the tests of `lan` were made with tinytuya, and `lan/tests/home-assistant.json` holds values from
the tests of Home Assistant (Apache-2.0), as [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) says. localtuya and
TuyaNet are under the GPL: read them for behaviour only and copy nothing.

Do not use the client id that Tuya issued to Home Assistant, and do not add a cloud client without a decision of the
maintainers.

## Pull requests

Open pull requests against `main`. The CI workflow (`.github/workflows/ci.yml`) checks every pull request and every
push to `main`: it tests and builds the program on an x86-64 and an arm64 runner, then packs the plugin without a
signature. A change to documentation, `renovate.json` or `.coderabbit.yaml` alone starts no run. Add a CHANGELOG entry
for user-visible changes.

CodeRabbit reviews a pull request once, when it is opened. Comment `@coderabbitai review` to review the commits since
then. Its settings live in `.coderabbit.yaml`.

SonarCloud analyses the code and its test coverage when the repository has the secret `SONAR_TOKEN`. Without it the job is
green too, and a notice in the run says that nothing was analysed. With it the job uploads the source to SonarCloud, also
while the repository is private. The project is described in `sonar-project.properties`.

Renovate keeps the crates and the GitHub Actions up to date. The Reeve SDK, the Rust toolchain in
`rust-toolchain.toml`, and the versions of `cargo-about`, `cargo-llvm-cov`,
`Reeve.PluginDev` and oras in the workflows are moved by
hand.

## Releasing

1. Move the changes under a new version heading in `CHANGELOG.md`.
2. Merge to `main`, then push the tag `vX.Y.Z`, or `vX.Y.Z-rc.N` for a prerelease. The tag sets the version of the
   plugin.

The workflow first checks that the tagged commit is on `main`. That guards against a mistake, not against an attacker: the
workflow file comes from the tagged commit, so whoever can push a tag can also change the check. What protects the signing
key is described below.

The Release workflow (`.github/workflows/release.yml`) runs CI and packs the two programs that CI tested, so a release
never contains a build that was not tested. It signs them with the `REEVE_PLUGIN_SIGNING_KEY` secret of the GitHub
Environment `release` under the `reeve` signer label. The secret must hold the Reeve publisher key; the workflow
checks its public half. It then pushes the plugin to `ghcr.io/reeve-iot/reeve-plugin-tuya:X.Y.Z` and creates the
GitHub Release with that version's `CHANGELOG.md` section as its notes. A version that is already on ghcr is not
pushed again, so do not move a published tag; to correct a bad release, publish the next version.

The first release may stop at the check whether the version is already published: ghcr can answer `denied` instead of `not
found` for a package that does not exist yet, and the workflow does not go on when it cannot tell. The owner then makes sure
that the package really does not exist, creates it once by pushing any artifact to it by hand under another tag, such as
`setup`, gives this repository write access in the settings of the package, and runs the job again. The package stays private until
the release is published, and the tag `setup` is deleted before the package is made public, because it would become public
with it.

After the first release a maintainer makes the package public in the organisation's package settings and runs the last
job again.

The signing key is an environment secret only, with no repository-level copy. A maintainer creates the `release`
environment once, with the secret and a deployment rule that admits only release tags (`v*`), as a tag rule rather than a
branch rule. A release waits for no approval, so anyone who can push a tag can reach the key: give write access only to
people who may release. Only an owner of the repository can set this up.
