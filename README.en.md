<img align="center" src="./archive/screenshot_20260923.png" alt="TMM Launcher screenshot">

<h1 align="center">TMM Launcher</h1>

<p align="center"><a href="./README.md">简体中文</a> · <strong>English</strong></p>

<p align="center"><sub><del><b>🥵 <i>There really are too many Minecraft launchers!</i></b></del></sub></p>

## Overview

TMM Launcher is an independent desktop launcher for Minecraft: Java Edition. It can launch basic modpacks and is usable for regular play.

### Development Status

#### Backend

##### Sign-in and Game Launch

- [x] Download recent vanilla Minecraft versions
- [x] Manage Minecraft instances
- [x] Manage player profiles
- [x] Generate JVM arguments
- [x] Launch Minecraft with an offline profile
- [x] Launch Minecraft with a third-party skin service account
- [ ] Launch Minecraft with a Microsoft account **(in progress)**

##### Mod Loader Support

- [x] Install NeoForge
- [x] Install Fabric
- [x] Install Fabric API alongside Fabric
- [ ] Install Forge
- [ ] One-click installation of Sinytra Connector versions

#### Frontend

- [x] Track Minecraft download progress
- [x] Initial UI design
- [x] Modrinth API integration
- [x] CurseForge API integration

## Arch Linux Packages

The Ubuntu build in GitHub Actions produces an Arch Linux x86_64 `.pkg.tar.zst` package alongside the other Linux artifacts. Download and extract the `tmml-linux-x86_64-pkg` workflow artifact, then run:

```sh
sudo pacman -U ./tmml-*.pkg.tar.zst
```

The [PKGBUILD](./packaging/archlinux/PKGBUILD) repackages the Debian package built by Tauri and reads the version from its metadata. To build the package locally on Arch Linux, first run `bun run tauri build --bundles deb`, then run:

```sh
mkdir -p src-tauri/target/release/bundle/pkg
cp packaging/archlinux/PKGBUILD src-tauri/target/release/bundle/pkg/
cp src-tauri/target/release/bundle/deb/*.deb src-tauri/target/release/bundle/pkg/tmml.deb
cd src-tauri/target/release/bundle/pkg
makepkg --geninteg >> PKGBUILD
makepkg --nodeps
```

## Download Sources and Mirrors in China

Under **Settings → Downloads**, you can independently choose the official source or a compatible mirror for Minecraft, Fabric, NeoForge, Modrinth, and CurseForge.

## Recommended Development Setup

We recommend [VS Code](https://code.visualstudio.com/) with the suggested workspace extensions.

> We recommend Bun as the package manager and Rust toolchain version 1.97.1 or later, managed with `rustup`.

### Suggested Extensions

- [Vue - Official](https://marketplace.visualstudio.com/items?itemName=Vue.volar) — Vue support
- [Tauri](https://marketplace.visualstudio.com/items?itemName=tauri-apps.tauri-vscode) — Tauri support
- [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer) — Rust support
- [Project Actions](https://marketplace.visualstudio.com/items?itemName=Julynx.project-actions) — shortcuts for running and testing the project locally
- [mdui](https://marketplace.visualstudio.com/items?itemName=zdhxiong.mdui) — UI library completions
- [TARUS](https://marketplace.visualstudio.com/items?itemName=mvoof.tarus-vscode-extension) — support for Tauri `invoke<>()` calls
- [Even Better TOML](https://marketplace.visualstudio.com/items?itemName=tamasfe.even-better-toml) — TOML support

## License

Unless otherwise noted, the source code is licensed under the GNU General Public License v3.0.

## Asset Credits

### Images

- Minecraft grass and dirt blocks and the Steve avatar: [Chinese Minecraft Wiki](https://zh.minecraft.wiki/)
- Default Tauri logo
- NeoForge logo: [NeoForged](https://github.com/neoforged)
- Fabric logo: [Fabric](https://github.com/FabricMC)

### Bundled Fonts

- UI font: [MiSans](https://hyperos.mi.com/font) ([license](./src/assets/fonts/mi/LICENSE.pdf))
- Monospace font: [JetBrains Mono Nerd Font](https://www.jetbrains.com/lp/mono/) ([Nerd Fonts project](https://www.nerdfonts.com/), [bundled font README](./src/assets/fonts/jb/README.md))
