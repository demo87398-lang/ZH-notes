# ZH便签

- 公开仓库为 [demo87398-lang/ZH-notes](https://github.com/demo87398-lang/ZH-notes)，本地远程名称为 `origin`。开发同步使用 `dev`。本地 `main` 暂以花笺 v1.2.0 为基准，`upstream` 用于读取上游源码。
- 开发同步仅包含源码及构建说明。正式发布前，在用户验收并确认发布去处后准备 Windows 程序包和发布标签，届时再配置云端构建。
- 首版是独立 Windows x64 本地试用版，沿用 Tauri 2 和系统 WebView2。单窗口运行，点右上角关闭后退出。
- 笔记以纯文本录入和复制，支持大分类、小分类、独立笔记和多个文字块，默认简体中文，可切换繁体中文。撤销重做历史保留到应用退出，超过容量时回收较旧的记录。
- 使用 Windows 文档目录中的 `ZH便签\数据`。从设置可查看并打开实际目录。首版从空数据启动，旧便签迁移待用户确认。
- 日常本地构建使用 Cargo 的 Windows MSVC 目标。真实凭证、工具链、真实资料和构建输出留在 Git 之外。按 v0.71 保留可复用工具和 Git 历史，临时产物按已授权范围清理。

## 本地构建

准备 Rust、Microsoft C++ Build Tools 和系统 WebView2 后，在仓库根目录运行下列命令。Tauri 直接嵌入 `web/`，前端无需安装 Node 依赖。

```powershell
cargo build --locked --release --target x86_64-pc-windows-msvc --manifest-path src-tauri/Cargo.toml
```

验证窗口时，用一份独立长文本检查复制与换行、中文输入、滚动、右键归类、撤销重做、自动保存和退出后恢复；同时记录简繁界面的实际截图。内存按应用归属的进程合计私有驻留。
