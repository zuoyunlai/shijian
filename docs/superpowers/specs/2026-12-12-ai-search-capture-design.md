# 拾笺 v0.4「语义检索、捕获判断与双语翻译」设计文档

日期：2026-12-12
状态：待确认（builder check 已修订）
上游设计：`docs/superpowers/specs/2026-12-12-ai-design.md`

## 1. 意图与缘由

v0.3 的 AI 助手已经能整理便签、提取待办和围绕便签对话，但「找回」仍然依赖关键词：
只记得意思、不记得原词时搜不到。同时，从剪贴板或其他 AI 工具捕获内容时，用户要手动
判断它是密钥、链接、摘录还是普通随记。v0.4 补上这两块：**语义检索**（embedding + 本地
向量索引）和**捕获判断**（快速模型给出「摘录/密钥」建议，由用户确认）。

## 2. 目标

- 语义检索：用可配置的 embedding 模型把明文便签转为向量，搜索时按语义相似度召回，
  与现有关键词搜索合并；索引可手动建立/重建，可选保存时增量更新
- 捕获判断：用「快速模型」判断捕获文本是密钥/链接/普通/摘录，给出理由与建议；
  只建议，不自动改标记
- 双语翻译：手动触发把卡片逐段译成另一种语言，译文以 `> 译文：…` 紧随原段落保存，
  重新翻译替换旧译文，卡片长期保留双语对照
- 模型角色化：chat / embedding / fast 三个角色，各自可配服务商、地址、模型与密钥；
  未单独配置时回退到通用模型
- 隐私：只索引明文便签；加密便签不发送、不建索引；锁定时所有角色不可用

## 3. 非目标（v0.4 不做）

- 加密便签的语义索引（包括“解锁后在内存中索引”）
- 自动应用捕获判断结果（例如自动加密/自动改摘录标记）
- 自动翻译（捕获时后台调用）
- 双栏并排排版、外部翻译服务或离线翻译模型
- 本地内置模型（继续用用户自己的服务商或 Ollama）
- 多模态 embedding（图片/附件向量）
- 流式输出、会话持久化

## 4. 反目标

- 不把明文便签批量发送给模型而不给明确确认
- 不让语义索引成为普通便签可用性的前置条件：索引不可用时搜索退化为关键词
- 不在锁定状态泄露任何便签内容或使用任何模型 key
- 不为语义检索引入服务器或外部数据库（继续本地 SQLite）

## 5. 约束

- OpenAI 兼容 `/embeddings` 接口；用户自带 key；Ollama 等本地服务无需 key
- 向量存本地 SQLite；便签数量级不大，使用暴力余弦相似度，不引入向量数据库
- 单条文本 ≤ 6000 字符；批量 embedding 每批 ≤ 16 条；超时 60s
- 加密便签永不进入 embedding 请求；锁定时 AI 命令拒绝
- 侧板宽度 360px；沿用现有设置页与 AI 视图形态

## 6. 方案比较

### 6.1 语义检索

| 方案 | 说明 | 取舍 |
|------|------|------|
| **A. Embedding + 持久向量（选定）** | 把明文便签正文转成向量存 SQLite，查询向量后余弦 Top-K | 真语义召回；需 embedding 服务与索引维护 |
| B. 查询改写（LLM 扩词） | 让 chat 模型把查询改写成关键词，再走现有搜索 | 只发送查询不发送便签，最轻；召回弱，并非真正语义检索 |
| C. 系统/外部检索扩展 | 依赖 OS 或第三方索引 | 平台碎片化、隐私不可控，排除 |

### 6.2 捕获判断

| 方案 | 说明 | 取舍 |
|------|------|------|
| **A. 快速模型建议（选定）** | 可配 fast 角色判断内容，给出种类/摘录建议与理由，用户应用 | 能判断“是否摘录”；每次捕获一次小请求 |
| B. 本地规则 | 复用现有分类器 | 零成本、离线；只能分密钥/链接/普通，判断不了摘录 |
| C. 自动应用 | 模型结果直接改标记 | 静默改数据，违背“先建议后应用”，排除 |

## 7. 总体架构

### 7.1 角色化模型配置

`AppSettings.ai` 增加两个角色：

```rust
pub struct AiRoleSettings {
    pub use_chat: bool,      // 默认 true：服务商/地址/密钥沿用 chat
    pub provider: String,    // use_chat = false 时生效
    pub base_url: String,
    pub model: String,       // embedding 必填；fast 留空 = 用 chat 模型
}
```

- **chat**：现有 `provider/base_url/model`（保持不变）。
- **embedding**：`use_chat` 默认 true（继承 chat 的服务商/地址/密钥），`model` 必填，
  例如 `BAAI/bge-m3`（SiliconFlow）、`text-embedding-3-small`（OpenAI）、
  `nomic-embed-text`（Ollama）。未填模型 → 语义检索不可用。
- **fast**：`use_chat` 默认 true；`model` 留空时使用 chat 模型；可指向更便宜的模型。
- 有效配置解析：`use_chat` 时 provider/baseUrl 取 chat；密钥优先取该角色自己的，
  否则用 chat 的密钥（仅当 provider/baseUrl 相同）；模型按角色规则。

### 7.2 密钥与迁移

- `ai.json.enc` 明文从 v1 的扁平结构 `{provider,baseUrl,apiKey}` 升级为 v2：
  `{"roles":{"chat":{...},"embedding":{...},"fast":{...}}}`（按需出现）。
- 读取时兼容 v1：没有 `roles` 字段则视为仅 chat。写入新格式；AAD 仍为 `ai-config`。
- 会话密钥 `AppState.ai_session` 从单个 key 改为按角色存放；锁定时清空全部角色。
- 外发提示：`ai.notice_acks: Vec<String>`（`provider|baseUrl` 指纹列表），兼容旧的
  `noticeAckFor`（视作 chat 的一次确认）。每个角色首次发送前按各自指纹提示。
  - 重建索引的确认框列出将发送的条数与服务商，确认后同时记录 embedding 角色的确认，
    后续语义查询不再重复提示。
  - 打开「保存时自动更新」视为一次明确确认；若该服务商尚未确认，先弹出同样的确认框。
  - 语义查询本身不弹窗：服务商未确认时不发送，静默退化为关键词搜索。

### 7.3 向量索引

- 表结构（在现有索引库中新建，无需 ALTER）：

```sql
CREATE TABLE IF NOT EXISTS note_vectors(
  path TEXT PRIMARY KEY,
  model_key TEXT NOT NULL,   -- "{provider}|{baseUrl}|{model}"
  dim INTEGER NOT NULL,
  vector BLOB NOT NULL,      -- f32 little-endian
  updated TEXT NOT NULL
);
```

- 只索引**明文**便签；加密便签跳过（并在其被加密/删除时移除对应向量）。
- 模型变化（`model_key` 不同）：旧向量不参与搜索；重建索引时覆盖。
- 索引构建：读取所有可索引便签（明文且正文非空），按 16 条一批调用 `/embeddings`；
  失败批次跳过并计数。命令返回 `{ indexed, skipped, failed }`，skipped = 加密或空正文。
- 向量生命周期：
  - 便签被加密、删除或移入回收站时移除其向量；解密后按自动更新设置重建。
  - 可选「保存时自动更新」（默认关）：只在会改变正文的保存路径触发（编辑器保存、
    AI 应用/存卡片、待办转换、新建/复制）；颜色、置顶等纯元数据变更不触发。失败静默。
  - 监听器触发的索引重建（外部/同步修改）只清理已不存在或已加密便签的向量，不自动
    重嵌正文变化的便签；这些变化需手动重建索引，`semantic_status` 的覆盖数可看出差异。
- 数据目录切换：清空向量表（与索引重建一致，避免旧目录向量混入）。

### 7.4 语义搜索链路

```
搜索框输入 → 并行：关键词搜索（现有 FTS/LIKE） + semantic_search(query)
semantic_search：取 embedding 角色 → 嵌入查询 → 读取当前 model_key 的向量 →
                  余弦相似度 Top-K（20）→ 按 rel_path 读取记录（遵守锁定规则）
前端合并：关键词结果在前，语义独有结果按相似度追加；去重；展示「语义」提示
```

- 语义不可用（AI 总开关关闭、未配置 embedding、未建索引、服务商未确认、锁定、请求
  失败）时静默退化为关键词搜索，不弹窗、不阻塞输入。
- 1–2 字查询也走语义（embedding 不依赖分词）。
- 结果仍是 `NoteRecord`，锁定加密便签不会出现（没有向量，且读取时打码）。

### 7.5 捕获判断链路

- 角色：fast（回退 chat）。
- 命令 `ai_classify(relPath) -> ClassifyReply`：
  `{ kind: "secret"|"link"|"note"|null, excerpt: bool, reason, raw }`。
  后端自己读取便签正文与来源信息，并执行与其它 AI 命令相同的规则（`ai.enabled`、
  锁定检查、角色 key 解析、加密便签需 `allow_encrypted`）；前端不传裸文本，避免绕过。
- 前端触发：
  1. 托盘「从剪贴板新建卡片」创建便签后：仅当 fast 角色就绪且其服务商已确认时自动
     请求，在编辑器顶部显示建议条；否则编辑器显示「让 AI 判断」按钮，点击才发送。
  2. 卡片菜单「AI 判断」：打开该便签的编辑器并触发判断，建议条显示在编辑器顶部。
- 建议只增加 front-matter 标记（`secret=true` / `excerpt=true`），从不清除已有标记；
  与当前标记一致的建议不显示对应按钮。分类 category 仍由本地分类器派生，不由模型写入。
- 失败/解析不出 → 建议条显示「未能判断」，不应用。

### 7.6 双语翻译

- 角色：chat。
- 表示：译文逐段插入原文之后，作为同一段落的引用块：

````
第一段原文

> 译文：First paragraph

第二段原文

> 译文：Second paragraph

```rust
fn main() {}
```
````

- 目标语言：`target=auto`（默认）按正文判断——CJK 字符多于拉丁字母时译为 `en`，
  否则译为 `zh`；操作时可显式指定 `zh` / `en`。
- 分段：按空行切分；围栏代码块（以三个反引号开头）视为不可翻译段，原样保留、不加译文；
  其余段落发送给模型。
- 翻译前先剥离已有的 `> 译文：…` 引用块，因此「再次翻译」是替换而不是叠加。
- 模型返回 JSON 字符串数组，长度必须等于可翻译段数；不一致时报错且不改便签。
- 预览与写入：命令返回合并后的完整正文 `body` 与请求时的 `sourceBody`；前端预览，
  用户点「插入译文」且 `sourceBody` 仍等于当前正文时才写回；原文已修改则提示重新翻译。
- 上限：正文超过 6000 字符时拒绝整体翻译，提示便签过长。
- 隐私：与其它 AI 命令相同的启用/锁定/加密允许检查；chat 服务商尚未确认外发时，
  编辑器内先显示确认条。

## 8. 数据与格式

### 8.1 `AppSettings.ai` 新增

```ts
{
  embedding: { useChat: boolean; provider: string; baseUrl: string; model: string },
  fast:      { useChat: boolean; provider: string; baseUrl: string; model: string },
  noticeAcks: string[],
  semanticAutoUpdate: boolean, // 默认 false
}
```

旧的 `noticeAckFor` 保留读取兼容，不再写入。

### 8.2 `ai.json.enc` v2

```json
{"roles":{"chat":{"provider":"deepseek","baseUrl":"https://api.deepseek.com/v1","apiKey":"…"}}}
```

角色可只出现在需要独立密钥时。读取 v1 扁平结构 → 视为 chat。

### 8.3 命令与 DTO

- `ai_status` 扩展：`embeddingReady`、`fastReady`、`semanticModel`、`noticeAcks`。
- `ai_set_key(role, key, remember)`：role = `chat|embedding|fast`（默认 chat）。
- `semantic_status() -> { configured, modelKey, indexed, total }`
  `total` = 可索引便签（明文且正文非空）数量
- `semantic_reindex() -> { indexed, skipped, failed }`（skipped = 加密或空正文）
- `semantic_update(relPaths: string[]) -> { indexed, skipped }`（自动更新 / 单条）
- `semantic_search(query: string, limit: number) -> SemanticHit[]`
  `SemanticHit { record: NoteRecord, score: number }`（前端合并时可忽略分数）
- `ai_test_embedding() -> { dim: number, model: string }`
- `ai_classify(relPath: string) -> ClassifyReply`
- `ai_translate(relPath: string, target?: "zh"|"en") -> TranslateReply`
  `TranslateReply { body, sourceBody, target, translated }`
- 以上命令均受 `ai.enabled`、锁定与角色 key 解析约束；语义搜索在不可用时静默退化。
- `NotePatch.secret: Option<bool>`（应用建议时写回）。

## 9. 界面

### 9.1 设置 → AI 助手（扩展）

```
[通用模型] 现有配置…
[语义检索]  使用通用服务商 ◯
            模型: BAAI/bge-m3
            索引: 已索引 42/57 条 · 重建索引 · 保存时自动更新 ☐
[快速判断]  使用通用服务商 ◯ · 模型（留空=通用）…
[API Key]   按角色显示保存/清除（仅在与 chat 不同服务商时需要）
```

- 重建索引前弹确认：将把 N 条可索引便签发送给 {provider}；带费用提示；确认后记住该
  服务商（不再重复提示）。
- 打开「保存时自动更新」若该服务商尚未确认，先弹同样确认。
- 测试 embedding：显示返回维度。

### 9.2 搜索

- 搜索框保持单行；语义命中时在结果上方显示小字「语义检索」。
- 无索引/不可用时无提示，行为与 v0.3 完全一致。

### 9.3 捕获建议条（编辑器顶部）

```
✨ AI 建议：这是一段摘录（理由…）  [标记为摘录] [标记为密钥] [忽略]
```

- 只显示与当前便签标记不同的建议；应用只增加 `excerpt`/`secret` 标记，从不清除。
- 未确认 fast 服务商时，建议条位置显示「让 AI 判断」按钮，不自动发送。
- 卡片菜单新增「AI 判断」：打开该便签的编辑器并显示建议条。

### 9.4 翻译（编辑器与卡片菜单）

- 编辑器工具栏新增「翻译」；卡片菜单新增「翻译」（打开该便签后触发）。
- 结果面板：目标语言、译文段数、合并后正文的滚动预览，
  按钮为 [插入译文] [换语言] [忽略]。
- chat 服务商尚未确认时，面板先显示「将把正文发送给 {provider}」与确认/取消。
- 插入后编辑器内容就地更新（不关闭编辑器）；加密便签仍以密文落盘。
- 原文在预览期间被修改时禁用插入，并提示重新翻译。

## 10. 隐私与安全分析

- **外发范围**：语义索引构建会发送所有明文便签（用户点击并确认）；查询只发送查询词；
  捕获判断只发送该条文本；翻译只发送当前便签正文。加密便签永不参与索引，
  翻译/判断加密便签需显式允许，锁定时全部拒绝。
- **锁定**：所有新命令走现有 `require_enabled` + key 解析 + 锁定检查；锁定时语义搜索
  静默退化、判断/翻译请求报「保险箱已锁定」。
- **密钥**：角色密钥仍由保险箱 VMK 加密；未配置保险箱时仅本次会话。
- **成本**：索引构建按便签数计费，确认框显示条数；自动更新默认关闭。
- **已知取舍**：向量本身是明文内容的派生数据（本地存储，不上传）；明文便签仍可被
  关键词搜索，不受影响。

## 11. 兼容与迁移

- 旧 `settings.json` 没有角色字段 → 默认 `use_chat=true`、模型空、语义不可用，行为与
  v0.3 一致；旧 `ai.json.enc` v1 → 视为 chat。
- `note_vectors` 表自动创建；旧索引库不受影响。
- 数据目录切换清空向量；重建由用户触发。
- 译文是正文的一部分，没有新文件或新字段；旧便签不受影响，重新翻译会替换旧译文块。
- 普通便签的关键词搜索、去重、同步行为不变。

## 12. 里程碑

- **M1 角色与密钥**：AiRoleSettings、ai.json.enc v2 + v1 迁移、按角色会话 key、
  noticeAcks 兼容
- **M2 Embedding 与向量**：`/embeddings` 客户端、向量表、status/reindex/update/test
- **M3 语义搜索**：查询向量、余弦 Top-K、前端搜索合并与「语义」提示、设置页索引控制
- **M4 捕获判断**：fast 角色、classify 命令与解析、NotePatch.secret、建议条与卡片菜单
- **M5 双语翻译**：分段/剥离/合并、翻译命令、预览插入与换语言、编辑器/卡片菜单入口
- **M6 文档与发布**：README、版本 0.4.0、发布

## 13. 验收标准

- 配置 embedding（SiliconFlow/OpenAI/Ollama）后可建立索引；`semantic_status` 显示
  已索引/明文总数；模型变更后旧向量不参与搜索
- 自然语言查询（与原文用词不同）能召回相关明文便签；关闭/无索引时退化为关键词搜索，
  行为与 v0.3 一致
- 加密便签不出现在任何 embedding 请求中；锁定时语义搜索退化、判断请求被拒绝
- 从剪贴板新建卡片后出现判断建议（或未确认服务商时出现「让 AI 判断」按钮）；应用后
  `excerpt`/`secret` 写入 front-matter，且不会清除已有标记；不应用则不改变便签
- `ai_classify` 对锁定/未允许的加密便签报错，不发送内容
- 索引构建前有明确的发送条数与服务商确认；自动更新默认关闭；AI 总开关关闭时语义搜索
  退化为关键词
- 中文长文点「翻译」后，每个原文段落之后出现 `> 译文：` 对照，代码块原样保留；
  再次翻译替换旧译文而不是叠加
- 模型返回段数不一致或原文在预览期间被修改时不写入，并给出提示
- 锁定/未允许的加密便签翻译被拒绝，不发送正文
- 旧设置与旧 `ai.json.enc` 升级后 chat 功能保持可用
