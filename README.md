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
  * **原片保险箱（真无损）**：比特级 100% 原始画质保留，未来随时可还原，适合相机原片、截图原稿与后期调色素材。
  * **日常省空间（视觉无损）**：采用 10-bit 色彩精度与现代编码（AVIF / JXL / AV1 / HEVC），肉眼观感与原片无异，体积缩小 60%~85%。
* **全格式智能路由引擎**：不依赖文件后缀名，自动探测真实编码与属性（透明通道、HDR、Live Photo 实况配对），为每种格式匹配最适配的无损/视觉无损方案，绝不对低码率视频重复压制。
* **四步全量元数据零丢失**：完整继承拍摄时间、GPS 定位、作者/版权信息（EXIF / XMP / IPTC）、苹果实况关联 ID、macOS Finder 颜色标签（`xattr`）以及文件创建/修改时间戳。
* **三重安全防呆兜底**：
  * **零破坏输出**：默认生成 `[原文件夹名]_已压缩` 镜像目录（高级选项支持原地替换并安全移入系统废纸篓）；
  * **负优化熔断**：单文件体积节省不足 5% 时自动放弃压缩产物并保留原文件；
  * **防爆盘保护**：磁盘剩余空间低于 3 GB 时自动安全暂停并清理临时文件，清理空间后支持断点续传。
* **原生轻量体验**：基于 **Tauri v2 (Rust + TypeScript)** 构建，安装包体积极小，原生支持 macOS 拖拽交互与防休眠后台队列。

## 🛠 技术栈

* **桌面外壳与调度核心**：Tauri v2 + Rust (`tokio` 异步并发调度、RAII 临时文件清理、Darwin `copyfile` 属性克隆)
* **前端界面**：TypeScript + Vue 3 / React + Tailwind CSS
* **内置媒体引擎（Sidecar）**：`ffmpeg` / `ffprobe` (`libsvtav1` & `videotoolbox`)、`libavif` (`avifenc`)、`libjxl` (`cjxl`)、`exiftool`

## 🚀 本地开发

```bash
# 1. 克隆仓库
git clone https://github.com/CalWade/plumeshrink.git
cd plumeshrink

# 2. 安装前端依赖
pnpm install

# 3. 启动 Tauri v2 开发环境
pnpm tauri dev

# 4. 构建 macOS 发布包 (Plume.app / .dmg)
pnpm tauri build
```
