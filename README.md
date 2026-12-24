<div align="center">
  <h1>🪶 轻羽 Plume</h1>
  <p><strong>零参数的 macOS 媒体无损与视觉无损智能压缩工具</strong></p>
  <p><em>Zero-config, lossless and visually lossless media compression for macOS.</em></p>
  <p>macOS 13+ · Apple Silicon / Intel · MIT · v0.1.0-beta.1</p>
</div>

拖入一个文件夹，选择「原片保险箱」或「日常省空间」。轻羽在 Mac 上逐个识别文件、选择编码方式、核对结果。默认将结果写到原目录旁的 `[原文件夹名]_已压缩`，保留子目录和原件。

**当前为源码 Beta。** 从[本地开发](#本地开发)开始运行，或从 [GitHub Releases](https://github.com/CalWade/plumeshrink/releases) 下载源码。此版本仅提供源码归档，首次构建需要联网下载依赖。处理照片和视频时，媒体文件留在本机。

<p align="center">
  <a href="docs/images/home.png"><img src="docs/images/home.png" width="49%" alt="轻羽主界面，可选择压缩模式并拖入文件夹"></a>
  <a href="docs/images/report.png"><img src="docs/images/report.png" width="49%" alt="阶段报告中的空间对比、保护原因、画质抽检和文件明细"></a>
</p>

<p align="center"><sub>点击可查看大图。报告截图使用示例文件和模拟统计，实际编码结果见下方实测。</sub></p>

## 选哪种模式

| 模式 | 适合的素材 | 轻羽会做什么 |
| --- | --- | --- |
| **日常省空间**（默认） | 旅行照片、录屏、剪辑完成的视频 | 以尽量保持观感为目标重新编码。默认优先节省空间，也可选择「极速省电」。 |
| **原片保险箱** | 需要还原的 JPEG、设计截图、后期视频素材 | 对 JPEG 验证逐字节还原，对其他支持的静态图核对像素，对支持的视频核对解码画面。无法安全转换时保留原件。 |

第一次使用，建议选一小份有代表性的素材，保留默认的「输出至新文件夹」。处理完成后，可从「画质抽检」或某一行的「对比」打开卷帘预览。照片支持同步放大、差异热力图及按需评分，视频支持同步播放和定位。

### 结果怎么看

- **已压缩**。输出通过对应的画面、文件信息和体积检查。可按节省空间排序，或从看板的 Top 5 直接打开对比。
- **自动保留**。原件有需要保护的内容，或写入元数据后节省的体积不超过 5%。点击原因标签可以查看同一类文件。
- **跳过**。包括非媒体文件、损坏或无法读取的文件。镜像输出会按原结构复制可读取的普通文件，例如 PDF 和 XMP。报告支持在 Finder 中定位、查看视频技术诊断和导出 CSV。

## 格式与保护规则

轻羽根据文件内容和媒体流选择处理方式。表中列出常见路径，遇到不支持的轨道、特殊色彩信息或校验失败时会在报告中说明原因。

| 输入 | 原片保险箱 | 日常省空间 |
| --- | --- | --- |
| 普通静态 JPEG | 可逆 JPEG XL，重建后核对 SHA-256 | 10-bit AVIF |
| 单层 PNG、BMP、TIFF | 无损 JPEG XL | 不透明图转 AVIF，带透明通道的静态图转 JPEG XL |
| HEIC、静态 WebP | 保留原件 | 按透明通道选择 AVIF 或 JPEG XL |
| GIF、APNG、动态 WebP | 保留原件 | 尝试动画 AVIF，核对帧数、时长和循环次数 |
| 相机 RAW、PSD/PSB、分层 TIFF、AVIF、JPEG XL | 保留原件 | 保留原件 |
| H.264、HEVC、VP9、AV1 等常规视频 | 保留原件 | 极限省空间用 AV1，极速省电用硬件 HEVC，通常输出 MP4 |
| ProRes、DNxHD 等中间编码视频 | 尝试 FFV1 / MKV | 按视频压缩倾向处理 |
| 含内封字幕的视频 | 仅处理支持的中间编码 | 优先通过 MKV 保留字幕，轨道或显示变换无法完整保留时保留原件 |

- **照片细节**。轻羽核对拍摄时间、GPS、作者和版权等信息，并尝试继承 Finder 标签、文件创建和修改时间。遇到可识别的动态照片、增益图、CMYK 印刷图或内嵌工作流会保留原件。扫描时跳过 macOS 照片图库包。
- **实况照片**。原片保险箱保留配对原件。日常模式保留实况视频，处理照片时核对关联标识与文件名。
- **视频试压**。日常模式结合编码、分辨率、帧率和主画面码率保护极低码率视频。对时长至少 3 分钟且收益难以判断的视频，取 20%、50%、80% 处各 1.5 秒试压。合计节省不足 4% 时保留原片，试压失败则继续全片处理。
- **中断恢复**。磁盘剩余空间低于 3 GB 或写入报告空间不足时，队列暂停并清理未完成的临时文件。腾出空间后可继续。

### 还原 JPEG

原片保险箱生成的可逆 JPEG XL 可用 `djxl` 还原，包括原始 JPEG 内嵌的 C2PA 内容凭证。以下命令适用于已将本地构建的应用放进「应用程序」目录的情况。

```bash
"/Applications/Plume.app/Contents/Resources/engines/bin/djxl" "照片.jxl" "还原的照片.jpg"
```

其他无损路径验证解码后的像素或画面，原始容器的字节排列可能改变。日常模式生成的 AVIF 不继承原 JPEG 的 C2PA 签名。如需保留可验证的原始凭证，请保管原件或使用可逆 JPEG XL。

## 压缩实测

下面是一台 Apple Silicon Mac 运行 `v0.1.0-beta.1` 画质回归的结果。使用「日常省空间」的「极限省空间」档，体积取自编码器生成的候选文件，最后一列按应用的 5% 体积规则判断。

| 样本 | 输入 → 候选（字节） | 画质指标 | 按体积判断 |
| --- | ---: | --- | --- |
| libavif 测试照片 JPEG | 19,438 → 20,773 | SSIMULACRA 2 · 83.31 | 保留原件 |
| 不透明测试图 PNG | 3,936 → 1,951 | SSIMULACRA 2 · 94.97 | 节省 50.4% |
| 透明测试图 PNG | 4,324 → 17,540 | SSIMULACRA 2 · 93.89 | 保留原件 |
| 运动图案 ProRes | 4,185,564 → 501,833 | VMAF · 99.20 | 节省 88.0% |
| 动态纹理 ProRes | 7,794,357 → 771,502 | VMAF · 95.29 | 节省 90.1% |

照片来自锁定版本的 libavif 测试集。其余图像由 FFmpeg 生成，两段合成视频均为 960 × 540、24 fps、2 秒。压缩收益受原编码和画面复杂度影响，尤其是已经压缩过的手机视频。可用下方画质回归命令复测。[样本与评分代码](src-tauri/src/quality.rs)

## 本地开发

应用基于 Tauri v2、Rust、Vue 3、TypeScript 和 Tailwind CSS。开发机需要 macOS 13 或更高版本、Xcode Command Line Tools、Rust stable、Node.js 22.12 或更新的 LTS 版本，以及 pnpm 10。编译媒体引擎还需要 Python 3.12+、CMake、Ninja 和 pkg-config，构建 Intel 包时还需要 NASM。

```bash
git clone https://github.com/CalWade/plumeshrink.git
cd plumeshrink
pnpm install --frozen-lockfile

# 使用项目锁定的媒体引擎，首次构建会下载并校验上游源码
python3 scripts/build-media.py

# 启动开发窗口
pnpm tauri dev
```

开发模式优先使用本项目已构建的媒体引擎，也支持在同一 Homebrew 前缀安装的 `ffmpeg`、`libavif`、`jpeg-xl` 和 `exiftool`。媒体引擎的版本和校验值见[源码清单](scripts/media-sources.json)。

### 构建应用

```bash
# 构建当前架构的 Plume.app 和磁盘映像
pnpm tauri build

# 在 Apple Silicon 上交叉构建 Intel 版本
rustup target add x86_64-apple-darwin
pnpm tauri build --target x86_64-apple-darwin
```

原生架构的产物位于 `src-tauri/target/release/bundle/`，指定目标时位于对应目标三元组的 `release/bundle/`。应用为 `macos/Plume.app`，磁盘映像为 `dmg/Plume-macOS-arm64.dmg` 或 `dmg/Plume-macOS-x86_64.dmg`。默认本地构建使用临时签名。

### 运行回归测试

```bash
pnpm build
swift src-tauri/tests/report_webview.swift
cargo test --locked --manifest-path src-tauri/Cargo.toml

# 另跑画质回归。下例使用 Homebrew 安装的 ffmpeg-full 提供 libvmaf
export PLUME_VMAF_FFMPEG="$(brew --prefix ffmpeg-full)/bin/ffmpeg"
cargo test --locked --manifest-path src-tauri/Cargo.toml quality_regression -- --ignored --nocapture
```

画质回归门槛为图片 SSIMULACRA 2 ≥ 82、视频 VMAF ≥ 93。这两项用于测试样本。批量任务按文件执行格式、元数据、画面和体积校验。报告界面回归在后台 WKWebView 中运行，覆盖 724 条混合记录、窄窗口、空报告和筛选联动。[GitHub Actions](https://github.com/CalWade/plumeshrink/actions)

## Beta 限制与反馈

- 「原地替换」会在校验通过后将原件移入系统废纸篓。原地替换后的画质对比需要仍能访问废纸篓中的原件。重要素材请先留好独立备份。
- 硬件编码和系统预览能力随芯片与 macOS 版本变化。部分视频的兼容抽检只显示片头最多 12 秒。动图抽检使用首帧。
- 欢迎通过 [Issues](https://github.com/CalWade/plumeshrink/issues) 反馈问题，附上 macOS 版本、芯片、所选模式和脱敏后的诊断信息。提交截图或 CSV 前，请检查文件名、路径和位置信息。

更多边界条件见[产品需求文档](docs/PRD.md)。Plume 源码使用 [MIT 许可证](LICENSE)。媒体引擎和其他依赖分别适用各自的许可证，构建脚本将上游媒体引擎的许可文件放入应用的 `Contents/Resources/engines/licenses/`。
