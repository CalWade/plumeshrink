# 轻羽 Plume 命名与标识符规范

| 维度 | 最终取值 | 使用位置 |
| --- | --- | --- |
| 应用显示名 | 中文界面 **轻羽 Plume**，英文界面 **Plume** | 菜单栏、Dock、应用图标下方及其他面向用户的 macOS 显示位置。README 主标题使用「轻羽 Plume」。 |
| 应用文件名 | `Plume.app` | 用户安装后在 Finder 中看到的应用包。 |
| GitHub 仓库 Slug | `plumeshrink` | [CalWade/plumeshrink](https://github.com/CalWade/plumeshrink)。 |
| macOS Bundle ID | `io.github.calwade.plumeshrink` | 从 `io.github.<GitHub 用户名>.plumeshrink` 展开，用户名取仓库所有者 `CalWade` 的小写。Tauri 使用 `identifier` 字段。 |
| Homebrew Cask 名 | `plumeshrink` | Homebrew Cask 索引中的名称。 |
| Apple Silicon 发行包 | `Plume-macOS-arm64.dmg` | 面向用户下载的磁盘映像，内含 `Plume.app`。 |
| Intel 发行包 | `Plume-macOS-x86_64.dmg` | 面向 Intel Mac 的磁盘映像，内含同名的 `Plume.app`。 |

产品功能、路由规则和兼容性目标见[产品需求文档](PRD.md)。
