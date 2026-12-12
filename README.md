# 拾笺（Shijian）

[![build](https://github.com/zuoyunlai/shijian/actions/workflows/build.yml/badge.svg)](https://github.com/zuoyunlai/shijian/actions/workflows/build.yml)

拾起散落的一页页便笺——拾笺是一个常驻桌面屏幕边缘的便签工具：托盘常驻、全局热键快速新建，
数据以 Markdown 文件保存在本地（可放入 OneDrive / 坚果云等网盘目录实现多设备同步）。
支持搜索、时间线浏览与重复内容清理；v0.2 起提供主密码加密的「保险箱」，v0.3 起提供
用户自带 API key 的「AI 助手」。

## 下载

在 [Releases](https://github.com/zuoyunlai/shijian/releases/latest) 页面下载对应平台的安装包：

| 平台 | 安装包 |
|------|--------|
| Windows 10/11（x64） | `shijian_0.3.2_x64-setup.exe` |
| macOS（Intel 与 Apple Silicon 通用） | `shijian_0.3.2_universal.dmg` |
| Linux（amd64） | `shijian_0.3.2_amd64.deb` / `shijian_0.3.2_amd64.AppImage` |

- macOS 安装包未签名，首次打开需右键 → 打开
- Linux 建议 X11 会话（Wayland 下贴边与全局热键受限）

## 保险箱（v0.2）

敏感便签（token、API key、口令）可以放进「保险箱」，用主密码加密保存：

- **加密方式**：主密码经 Argon2id 派生密钥，包裹随机生成的保险箱主密钥（VMK）；
  便签正文与附件用 AES-256-GCM 加密（AAD 绑定便签 id / 附件路径，防篡改与对调）。
- **按便签加密**：普通便签仍是可直接打开、搜索、同步的明文 Markdown，只有你加密的
  便签正文变为密文。`vault.json`（包裹后的 VMK）随数据目录同步，多台设备用同一主密码
  即可解开。
- **锁定 / 解锁**：启动时默认锁定；面板收起超过设定时间（默认 5 分钟）自动锁定；也可
  随时点击顶部锁图标立即锁定。锁定时加密便签打码显示，正文不可搜索、不可复制、不可编辑。
- **剪贴板**：复制便签内容 30 秒后，若剪贴板内容未被改动则自动清空（可在设置中关闭）。
- **批量迁移**：设置 → 保险箱 可把现有「密钥」类便签（分类或标记为密钥）及其附件一键
  加密，也可全部解密回明文。
- **主密码无法找回**：忘记密码将永久无法解密这些便签，请离线备份密码。

安全取舍：便签元数据（来源标题、时间、颜色）仍为明文；网盘冲突产生的多个
`vault*.json` 会自动选用最新的可解锁文件并在设置页提示。**启用保险箱后，请不要再用
v0.1.x 旧版本编辑该目录**——旧版本保存时会丢掉加密字段，使正文变成不可解密的裸密文。

## AI 助手（v0.3）

在侧板内使用你自带的模型 API，对便签做整理、提取待办和追问研究：

- **能力**：整理归纳（摘要 + 关键词）、从正文提取待办、以当前便签或搜索结果作为上下文
  多轮对话；AI 回答和整理结果都可一键存为便签卡片；托盘菜单「从剪贴板新建卡片」可把
  其他 AI 工具的回复快速沉淀为便签。
- **模型配置**：设置 → AI 助手，支持 OpenAI 兼容接口的预设（DeepSeek / SiliconFlow /
  OpenAI / Ollama / 自定义），可改 baseUrl 与模型名；Ollama 等本地模型无需 API key。
- **密钥安全**：API key 由保险箱主密钥加密存放在 `ai.json.enc`（需保险箱解锁），或选择
  「仅本次会话使用」只留在内存；绝不会写入 `settings.json`、索引或日志。
- **隐私边界**：AI 默认关闭，每次请求都由你触发，第一次外发前会提示内容将发送给哪个
  服务商；锁定时 AI 立即不可用并清空会话；锁定的加密便签永不发送，加密便签需在设置中
  显式允许；用加密便签做上下文生成的卡片默认也加密；会话仅保存在内存，锁定或退出即清空。
- **成本**：token 费用由你的模型服务商收取，拾笺不做后台调用、不自动重试。

语义检索（embedding）与捕获时的内容判断计划在 v0.3.1 作为可选能力提供。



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

