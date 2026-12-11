# 拾笺（Shijian）

拾起散落的一页页便笺——拾笺是一个常驻桌面屏幕边缘的便签工具：托盘常驻、全局热键快速新建，
数据以 Markdown 文件保存在本地（可放入 OneDrive / 坚果云等网盘目录实现多设备同步）。
支持搜索、时间线浏览与重复内容清理。

## 运行与构建

需要 Node.js、Rust 及 Tauri 2 的系统依赖。

```bash
npm install          # 安装前端依赖
npm run tauri dev    # 开发模式启动
npm run tauri build  # 构建 NSIS 安装包（输出到 src-tauri/target/release/bundle/nsis/）
```

## 许可证

MIT

