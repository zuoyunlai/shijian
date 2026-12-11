# 拾笺（Shijian）

[![build](https://github.com/zuoyunlai/shijian/actions/workflows/build.yml/badge.svg)](https://github.com/zuoyunlai/shijian/actions/workflows/build.yml)

拾起散落的一页页便笺——拾笺是一个常驻桌面屏幕边缘的便签工具：托盘常驻、全局热键快速新建，
数据以 Markdown 文件保存在本地（可放入 OneDrive / 坚果云等网盘目录实现多设备同步）。
支持搜索、时间线浏览与重复内容清理。

## 下载

在 [Releases](https://github.com/zuoyunlai/shijian/releases/latest) 页面下载对应平台的安装包：

| 平台 | 安装包 |
|------|--------|
| Windows 10/11（x64） | `shijian_0.1.1_x64-setup.exe` |
| macOS（Intel 与 Apple Silicon 通用） | `shijian_0.1.1_universal.dmg` |
| Linux（amd64） | `shijian_0.1.1_amd64.deb` / `shijian_0.1.1_amd64.AppImage` |

- macOS 安装包未签名，首次打开需右键 → 打开
- Linux 建议 X11 会话（Wayland 下贴边与全局热键受限）

## 平台支持

| 平台 | 状态 | 安装包 |
|------|------|--------|
| Windows 10/11 | 完整功能 | NSIS 安装包 |
| macOS | 编译与打包可用 | dmg |
| Linux (X11) | 编译与打包可用 | deb / AppImage |

暂未跨平台的能力：

- **记住源**（前台窗口标题/应用、剪贴板网页来源）目前只在 Windows 上实现；
  macOS / Linux 上便签照常保存，只是不带来源
- Linux 的 Wayland 会话不允许应用自行定位窗口，侧板贴边与全局热键会退化，建议使用 X11

构建产物由 GitHub Actions 在三平台自动生成，见 [Actions](https://github.com/zuoyunlai/shijian/actions)。

## 运行与构建

需要 Node.js、Rust 及 Tauri 2 的系统依赖。

```bash
npm install          # 安装前端依赖
npm run tauri dev    # 开发模式启动
npm run tauri build  # 构建 NSIS 安装包（输出到 src-tauri/target/release/bundle/nsis/）
```

## 许可证

MIT

