<img align=center src="./archive/screenshot_20260923.png"></img>

<h1 align=center>Too Many Minecraft Launcher</h1>

<p align=center><sub><del><b>🥵<i>Minecraft 启动器真的太多啦~！</i></b></del></sub></p>

## 介绍

> <del>_注：目前项目仍作为空壳，还不能实现完整的 Minecraft 启动器体验_</del>
>
> <del>_已完成启动功能，现在正在进行 UI 交互设计，完善启动器体验中_</del>
> 
> 可以实现一些基础整合包的启动与长期游玩

### 正在实现

#### 后端

##### 登录+启动 Minecraft

- [x] 原版较新版本 Minecraft 下载
- [x] Minecraft 实例管理
- [x] 游戏档案管理
- [x] JVM 参数生成
- [x] Minecraft 启动（离线）
- [x] Minecraft 启动（皮肤站）
- [ ] Minecraft 启动（微软正版）**（正在实现）**

##### ModLoader 适配

- [x] NeoForge 加载器安装
- [x] Fabric 加载器安装
- [x] Fabric Api 附带安装
- [ ] Forge 加载器安装
- [ ] 一键安装信雅互联版本

#### 前端

- [x] MC 下载进度监测
- [x] UI 初步设计
- [x] Modrinth api 适配
- [x] Curseforge api 适配

## Linux PKG 分发

GitHub Actions 的 Ubuntu 构建会在原有 Linux 产物之外，额外生成 Arch Linux x86_64 的 `.pkg.tar.zst` 安装包。下载 workflow 的 `too-many-minecraft-launcher-linux-x86_64-pkg` artifact，解压后运行：

```sh
sudo pacman -U ./too-many-minecraft-launcher-*.pkg.tar.zst
```

打包配方位于 `packaging/archlinux/PKGBUILD`，复用 Tauri 构建的 Debian 包，并从包内读取版本号。若要在 Arch Linux 上本地打包，先用 `bun run tauri build --bundles deb` 生成 Debian 包，再运行：

```sh
mkdir -p src-tauri/target/release/bundle/pkg
cp packaging/archlinux/PKGBUILD src-tauri/target/release/bundle/pkg/
cp src-tauri/target/release/bundle/deb/*.deb src-tauri/target/release/bundle/pkg/too-many-minecraft-launcher.deb
cd src-tauri/target/release/bundle/pkg
makepkg --geninteg >> PKGBUILD
makepkg --nodeps
```

## 下载源与中国镜像

Minecraft、Fabric、NeoForge、Modrinth 与 CurseForge 可在「设置 → 下载」分别选择官方或兼容镜像。

## 推荐的 IDE 配置

本项目建议使用 [VS Code](https://code.visualstudio.com/) 开发，安装工作区所有的建议插件可获得最佳开发体验。

> 建议使用 `bun` 作为包管理器，且 `rustup` 1.97.1 版本以上

### 建议的插件

- [Vue - Official](https://marketplace.visualstudio.com/items?itemName=Vue.volar)（Vue 支持）
- [Tauri](https://marketplace.visualstudio.com/items?itemName=tauri-apps.tauri-vscode)（Tauri 支持）
- [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer)（Rust 支持）
- [Project Actions](https://marketplace.visualstudio.com/items?itemName=Julynx.project-actions)（快速启动本地项目测试）
- [mdui](https://marketplace.visualstudio.com/items?itemName=zdhxiong.mdui)（UI 库语法联想支持）
- [TARUS](https://marketplace.visualstudio.com/items?itemName=mvoof.tarus-vscode-extension)（Tauri `invoke<>()` 关联支持）
- [Even Better TOML](https://marketplace.visualstudio.com/items?itemName=tamasfe.even-better-toml)（TOML 支持）

## 开源许可

除特别注明的部分外，代码均使用 GPL-v3.0 协议进行开源。

## 部分素材来源

### 图片素材

- Minecraft 草方块与泥土、Steve 皮肤头像：[Minecraft 中文 Wiki](https://zh.minecraft.wiki/)
- Tauri 默认 Logo
- Neoforge Logo：[Neoforged](https://github.com/neoforged)
- Fabric Logo：[Fabric](https://github.com/FabricMC)

### 嵌入字体

- 界面字体：[MiSans](https://hyperos.mi.com/font) (请查阅 [LICENSE.pdf](/src/assets/fonts/mi/LICENSE.pdf))
- 代码/等宽字体：[JetBrains Mono Nerd Font](https://www.jetbrains.com/lp/mono/)（[Nerd Font 项目](https://www.nerdfonts.com/)，请查阅 [README.md](/src/assets/fonts/jb/README.md)）
