# Releasing MĒDU (desktop)

A release is made by pushing a version tag. GitHub Actions (`.github/workflows/release.yml`) then
builds every platform and publishes the GitHub release with its notes. Nothing is built by hand.

| Platform | Built on | Files |
|---|---|---|
| Linux | Ubuntu 24.04 (so it runs on glibc 2.39+) | `.deb`, `.rpm`, `.tar.gz` |
| Windows | Ubuntu, cross-compiled with mingw | portable `.exe` |
| macOS | macOS, universal (Apple Silicon + Intel) | `.zip` with `MĒDU.app` |
| Linux, Flatpak | the Freedesktop 26.08 SDK | `.flatpak` bundle (any distro) |
| Linux, Snap | Ubuntu 24.04 (core24) | `.snap`, also uploaded to the Snap Store |

Every release also gets `SHA256SUMS`.

## Versions

- Semantic versions: `MAJOR.MINOR.PATCH`. Bump PATCH for fixes, MINOR for new features, MAJOR for
  breaking changes (for example, settings that no longer carry over).
- The version lives in one place: `version` in `Cargo.toml`. The packaging scripts and the macOS
  `Info.plist` read it from there.
- The tag is the version with a `v` in front: `v0.2.0`. The workflow refuses a tag that doesn't
  match `Cargo.toml`.
- Desktop, Android and server are versioned separately, each in its own repository.

## Before releasing

The Build workflow (`.github/workflows/build.yml`) compiles every platform on each push that changes
the code. Check it's green on `main` before tagging: `gh run list --workflow build.yml -L 1`.

## Steps

1. Bump `version` in `Cargo.toml`, then run `cargo build` so `Cargo.lock` picks it up. Add a
   `<release>` for it at the top of `packaging/linux/pe.boniface.medu.metainfo.xml` (Flathub and the
   software centres show it).
2. Write the release notes in `docs/releases/v<version>.md`: what's new, what's fixed and anything
   people need to know when upgrading. They become the release's description. The workflow refuses
   a tag without this file.
3. Commit and push:
   ```sh
   git commit -am "Release 0.2.0"
   git push
   ```
4. Tag and push the tag:
   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```
5. Watch the build: `gh run watch` (about 15 minutes). The release appears at
   https://github.com/craftpip/medu/releases when every platform has built.
6. Website: the download page links straight to this version's files, so once the release is
   out, rebuild the site and push it. The desktop version is read from `Cargo.toml`:
   ```sh
   python3 scripts/site/build_site.py .
   git commit -am "Website: link the 0.2.0 downloads" && git push
   ```
   The Website workflow publishes it to GitHub Pages. Don't push this before the release exists,
   or the buttons lead nowhere.

## App stores

The Linux app ID is `pe.boniface.medu`: the window, the desktop file, the icon, the metainfo file
and the single-instance D-Bus name all use it. Never change it: the stores and every install key on it.

### Snap Store

Every release uploads the `.snap` to the `stable` channel of the `medu` snap, once the
`SNAPCRAFT_STORE_CREDENTIALS` secret exists. Set it up once:

1. Sign in at https://snapcraft.io with an Ubuntu One account and register the name `medu`
   (`snapcraft register medu`).
2. Make a login for GitHub and save it as the secret:
   ```sh
   snapcraft export-login --snaps=medu --channels=stable,candidate --acls=package_upload - \
     | gh secret set SNAPCRAFT_STORE_CREDENTIALS -R craftpip/medu
   ```
   The login expires after a year; run this again when uploads start failing.

### Flathub

Flathub builds MĒDU itself from its own repository, `github.com/flathub/pe.boniface.medu`, which
holds `pe.boniface.medu.yml` and `cargo-sources.json`. Flathub requires building offline, so its
manifest differs from `packaging/flatpak/pe.boniface.medu.yml` in two places: the source is this
repository at the release tag (`type: git`, `tag:` and `commit:`), and the crates come from
`cargo-sources.json` instead of the network (`cargo --offline build`).

`packaging/flathub/` keeps a copy of Flathub's files (the manifest and `flathub.json`); update it
alongside the Flathub repository so the two stay the same.

For each release, after the release workflow has run:

1. Download `cargo-sources.json` from the run's `flathub-cargo-sources` artifact:
   `gh run download <run id> -n flathub-cargo-sources`.
2. In the Flathub repository, update the `tag` and `commit` in `pe.boniface.medu.yml`, replace
   `cargo-sources.json`, and open a pull request. Flathub's bot builds it; merge once it passes and
   the update reaches users within hours.

The first submission is a pull request to `github.com/flathub/flathub` (branch `new-pr`). Flathub
then asks to verify `boniface.pe` by serving a token at
`https://boniface.pe/.well-known/org.flathub.VerifiedApps.txt`.

## Fixing a release

- **Notes:** edit `docs/releases/v<version>.md`, push, then re-run the workflow:
  `gh workflow run release.yml -f tag=v0.2.0`. That replaces the notes and the files.
- **A broken build:** don't move a published tag. Fix it and release the next PATCH version.

## Building locally

The same scripts the workflow runs:

```sh
scripts/package-linux.sh    # needs: cargo install cargo-deb cargo-generate-rpm
scripts/build-windows.sh    # needs the x86_64-pc-windows-gnu target and mingw-w64
scripts/package-macos.sh    # on a Mac
```

Linux packages built on a new distro only run on equally new ones (glibc), so publish the ones
GitHub builds.
