<div align="center">
  <h1>🪶 轻羽 Plume</h1>
  <p><strong>零参数的 macOS 媒体无损与视觉无损智能压缩工具</strong></p>
  <p><em>Zero-config, safe, and visually-lossless media compressor for macOS.</em></p>
</div>

---

## ✨ 为什么做轻羽（Plume）？

市面上的媒体压缩工具往往把 `CRF`、`色深`、`量化表`、`编码器预设` 等复杂参数一股脑甩给用户；而普通一键压缩工具又存在隐私泄露、画质劣化，甚至把**拍摄时间、GPS 定位和作者信息弄丢**的风险。

**轻羽（Plume）** 专为普通用户与创作者设计：你不需要懂任何编解码原理，只需根据用途做出一次选择，剩下的交给全自动智能路由引擎。

## 🎯 核心特性

* **场景化二选一，告别参数焦虑**
  * **原片保险箱（真无损）**支持逐字节还原 JPEG，逐像素校验无损静态图，并逐帧校验无损视频画面。相机 RAW 保留原件。
  * **日常省空间（视觉无损）**采用 AVIF / JXL / AV1 / HEVC，面向旅行照片和成品视频。预期节省 60%～85%，实际结果取决于素材，可在逐文件报告中查看。
* **全格式智能路由引擎**：不依赖文件后缀名，自动探测真实编码与属性（透明通道、HDR、Live Photo 实况配对），为每种格式匹配最适配的无损/视觉无损方案，绝不对低码率视频重复压制。
* **四步元数据继承**覆盖拍摄时间、GPS 定位、作者/版权信息（EXIF / XMP / IPTC）、苹果实况关联 ID、macOS Finder 颜色标签（`xattr`）以及文件创建/修改时间戳。
* **三重安全防呆兜底**：
  * **零破坏输出**：默认生成 `[原文件夹名]_已压缩` 镜像目录（高级选项支持原地替换并安全移入系统废纸篓）；
  * **负优化熔断**：写入元数据后，单文件体积节省不超过 5% 时自动保留原文件；
  * **防爆盘保护**：磁盘剩余空间低于 3 GB 时自动安全暂停并清理临时文件，清理空间后支持断点续传。
* **本机处理**。可拖入整个文件夹。后台队列在处理时阻止系统自动休眠，完成后支持在 Finder 打开结果和导出 CSV 明细。

「原片保险箱」对 JPEG 尝试可逆压缩。轻羽在输出前会还原 JPEG 并核对 SHA-256，原文件内嵌的 C2PA 内容凭证也随 JPEG 一起恢复。「日常省空间」将带内容凭证的普通 JPEG 按常规照片编码为 10-bit AVIF，并继承 EXIF 拍摄时间和 GPS。C2PA 凭证随原始 JPEG 保留。

```bash
"/Applications/Plume.app/Contents/Resources/engines/bin/djxl" "照片.jxl" "还原的照片.jpg"
```

## 🛠 技术栈

* **桌面与调度**使用 Tauri v2 和 Rust。图片并行、视频独占队列，单文件以持久化记录恢复。通过 ImageIO 读取图像，使用 Darwin `copyfile` 克隆扩展属性，通过 macOS 废纸篓回收已替换的原件。
* **界面**使用 Vue 3、TypeScript 和 Tailwind CSS。
* **随应用打包的媒体引擎**包括 FFmpeg / FFprobe（SVT-AV1、VideoToolbox、FFV1）、libavif、libjxl 和 ExifTool。

## 🚀 本地开发

目标系统为 macOS 13 及以上。开发机需要 Xcode Command Line Tools、Rust stable、Node.js 22.12 或更新的 LTS 版本，以及 pnpm 10。

```bash
# 1. 克隆仓库
git clone https://github.com/CalWade/plumeshrink.git
cd plumeshrink

# 2. 安装前端依赖
pnpm install --frozen-lockfile

# 3. 启动 Tauri v2 开发环境
pnpm tauri dev

# 4. 构建 macOS 发布包 (Plume.app / .dmg)
pnpm tauri build
```

开发模式优先使用本项目已构建的媒体引擎，也支持 Homebrew 安装的 `ffmpeg`、`libavif`、`jpeg-xl` 和 `exiftool`。发布构建需要 Python 3.12+、CMake、Ninja 和 pkg-config，构建 Intel 包还需要 NASM。第一次打包会下载并校验锁定的上游源码，之后复用本地构建缓存。安装 DMG 的用户无需另装这些工具。

在 Apple Silicon 上可用以下命令构建 Intel 版本。

```bash
rustup target add x86_64-apple-darwin
pnpm tauri build --target x86_64-apple-darwin
```

原生架构的产物位于 `src-tauri/target/release/bundle/`，指定目标的产物位于对应目标三元组的 `release/bundle/` 下。应用为 `macos/Plume.app`，磁盘映像为 `dmg/Plume-macOS-arm64.dmg` 或 `dmg/Plume-macOS-x86_64.dmg`。

开发验收可运行 `pnpm build` 和 `cargo test --manifest-path src-tauri/Cargo.toml`。格式路由和保留原件的条件见[产品需求文档](docs/PRD.md)。

画质回归使用生产编码路径。JPEG 与无透明通道的彩色 PNG 覆盖两档 AVIF，另测灰度 PNG 的单通道及透明图的 JPEG XL 路径。图像样本要求 SSIMULACRA 2 ≥ 82，视频样本要求 VMAF ≥ 93。VMAF 使用开发机上启用 `libvmaf` 的 FFmpeg。以下示例使用 Apple Silicon 上的 Homebrew `ffmpeg-full`。

```bash
python3 scripts/build-media.py --arch arm64
export PLUME_TEST_ENGINE_BIN="$PWD/src-tauri/target/engines-arm64/bundle/bin"
export PLUME_VMAF_FFMPEG="$(brew --prefix ffmpeg-full)/bin/ffmpeg"
cargo test --locked --manifest-path src-tauri/Cargo.toml quality_regression -- --ignored --nocapture
```
