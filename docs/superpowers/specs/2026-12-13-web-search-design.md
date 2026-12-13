# 联网搜索：现状、能力盘查与分阶段规划

> 本文是「拾笺的 AI 能不能联网、能联哪些、下一步做什么」的整体规划。
> 所有关于本仓库的结论都在 `0a9b592` 上重新核过行号；所有关于第三方 API 的结论都标注了出处，
> **未核实的一律写「未核实」，不凭记忆断言**——本项目已经因为凭记忆判断「DeepSeek 没有搜索 API」
> 而返工过一次，那次错误的代价是一整轮开发方向。
>
> **范围（产品负责人已确认）**：只解决「让 AI 能查外部资料」这一件事。
> **不做多引擎聚合、不做重排、不做垂直站内检索、不抓搜索引擎结果页**。
> 这个范围直接决定了第三节的借鉴清单要砍掉哪些。

## 一、现在是什么状态

拾笺的联网搜索走的是**厂商服务端工具**路线：声明工具，服务商自己搜，客户端不发任何搜索请求。

| 环节 | 实现 | 位置 |
|---|---|---|
| 声明工具 | `deepseek_web_search` + `deepseek_read_url` | `src-tauri/src/ai/commands.rs:550` |
| 服务商门禁 | `enable_web = web && cfg.provider == "deepseek"` | `src-tauri/src/ai/commands.rs:598` |
| 关闭思考模式 | 联网时发 `thinking: {"type":"disabled"}` | `src-tauri/src/ai/client.rs:99-101` |
| 超时 | 普通 60s，联网 150s | `src-tauri/src/ai/client.rs:66,68` |
| 引用解析 | `message.annotations[].url_citation` → `citations` | `src-tauri/src/ai/client.rs:118` |
| 搜索计数 | `usage.server_tool_use.tool_search` → `searches` | `src-tauri/src/ai/client.rs:118` |
| 前端开关 | 仅 DeepSeek 显示 | `src/lib/components/AiView.svelte:59,386` |
| 前端状态 | 会话级，不持久化 | `src/lib/stores.svelte.ts:116,813` |
| IPC 契约 | `aiChat(messages, relPaths, extend, web)` | `src/lib/ipc.ts:628` |

### 一个曾经踩过的坑，写进文档防止再犯

DeepSeek 的 `thinking` 字段**省略时默认开启**。开着思考 + `deepseek_web_search` 会变成
**深度搜索**（反复搜索、开页、页内查找，文档写的上限约 20 次工具调用），一次问答拖到几十秒到两分钟，
用户看到的就是「一直卡在生成中」。

这也解释了为什么「关掉思考」不是优化、而是**这个功能能不能用**的前提。
`client.rs:202-205` 的注释就是为此写的。

### 当前的能力边界（诚实版）

- 只有 DeepSeek 能用，其余四家（SiliconFlow / OpenAI / Ollama / 自定义）**开关直接消失**
- 模型不总会搜。`deepseek_web_search` 是"模型自行判断是否搜索"，问一句「解释一下向量检索」它不会搜
- 读链接（`deepseek_read_url`）已声明，但没在 UI 上说明，用户不知道可以贴 URL
- 搜索次数虽然采集了，但在界面上只是一行小字，不显眼

## 二、第三方能力盘查

### 已核实（官方文档，2026-12-13）

| 服务商 | 联网方式 | 形态 | 额外 key | 计费 | 出处 |
|---|---|---|---|---|---|
| **DeepSeek** | `tools:[{"type":"deepseek_web_search"},{"type":"deepseek_read_url"}]` | 服务端工具 | 否 | 搜索不计费，只算 token | [Web Tools](https://api-docs.deepseek.com/guides/web_tools/) |
| **智谱 GLM** | `tools:[{"type":"web_search","web_search":{"enable":"True","search_engine":"search_pro",…}}]` | 服务端工具 + 子参数 | 否 | 0.01–0.05 元/次 | [联网搜索](https://docs.bigmodel.cn/cn/guide/tools/web-search) |
| **阿里 Qwen** | 顶层 `enable_search: true` + `search_options:{search_strategy, forced_search, …}` | **请求参数，不是工具** | 否 | 约 0.003–0.004 元/次 | [百炼 联网搜索](https://help.aliyun.com/zh/model-studio/web-search) |
| **Kimi** | 独立接口 `POST /v1/tools/search`、`/v1/tools/search_pro`、`/v1/tools/fetch` | **App 自己搜** | 否 | 按接口计费 | [联网搜索最佳实践](https://platform.kimi.com/docs/guide/best-practices-for-web-search) |
| **OpenRouter** | 模型名后加 `:online`，如 `openai/gpt-5.2:online` | 网关侧插件，**模型无关** | 否（用同一个 key） | 按搜索传递计费 | [Web Search](https://openrouter.ai/docs/guides/features/plugins/web-search) |
| **MiniMax** | `tools:[{"type":"web_search"}]`（Responses）或 `{"type":"web_search_20250305","name":"web_search"}`（Messages） | 服务端工具，但**仅限两条非聊天协议** | 否 | **未核实**（文档未列计费） | [服务端工具（Beta）](https://platform.minimax.net.cn/docs/guides/server-tools) |
| **OpenAI（Chat Completions 路线）** | 顶层 `web_search_options: {}`，**且模型必须是 `gpt-5-search-api`** | 顶层字段，不是 `tools`；返回 `annotations[].url_citation` | 否 | 按搜索计费 | [Web search](https://platform.openai.com/docs/guides/tools-web-search) |

**四家四种形态**，这是本文最重要的一条结论：

```
DeepSeek  ─┐
GLM       ─┼→ 都是 POST /chat/completions，但 tools/参数结构互不相同
Qwen      ─┘   （Qwen 连 tools 都不是，是顶层参数）

Kimi      ───→ 另一条路：先调它自己的搜索接口，再把结果拼进上下文

OpenRouter ───→ 又一条：同一个 /chat/completions，靠模型名后缀触发
```

### 未核实（本次未能取得官方文档，**不得据记忆实现**）

| 对象 | 情况 |
|---|---|
| **Anthropic / Claude** | `docs.anthropic.com` 被跳转到 `claude.com/app-unavailable-in-region`，区域封锁，无法读取。服务端工具的具体类型名、版本号、返回结构**全部未核实** |
| **豆包 / 火山方舟** | 未查得官方文档 |

> 这几家要支持时，**先取到官方文档再动手**。凭记忆写第三方 API 是本项目已经付过代价的错误模式。


### MiniMax：能对话，但联网只在另外两条协议上

MiniMax 容易被误归进阶段 1，实际上不能。它的服务端工具文档写得很清楚：

| 项 | 内容 |
|---|---|
| 可用工具 | 只有 `web_search` 一个 |
| 支持接口 | **Anthropic Messages API**（`/anthropic/v1/messages`）与 **OpenAI Responses API**（`/v1/responses`） |
| **不支持** | **`/v1/chat/completions`**——也就是拾笺目前唯一实现的那条 |
| 状态 | **Beta**，官方明示行为与参数可能变化 |
| 计费 | **文档未说明是否额外计费**，接入前须查定价页 |

但是 MiniMax **有 OpenAI 兼容端点** `https://api.minimax.io/v1`，所以它可以用「自定义服务商」接进来对话，
只是**联网开关点了也没用**。这正是阶段 0 要解决的那种错觉。

**归类结论：MiniMax 属于阶段 2，不属于阶段 1。**
阶段 1 的三家（GLM / Qwen / Kimi）都是在现有路径上改参数或换 tools；
MiniMax 要新开应答协议，成本与原生支持 OpenAI / Anthropic 同一量级。

**一个间接收获**：这份文档写明 Anthropic Messages API 的工具类型是带版本号的
`web_search_20250305`。此前 Anthropic 官方文档因区域封锁读不到，这个类型名等于得到了一个
**间接但有据**的确认。本文仍不把它列为「已核实官方原文」，但记录来源。

### 一个反直觉的发现

阿里百炼的[支持矩阵](https://help.aliyun.com/zh/model-studio/web-search)把「模型」与「联网能力」拆成两个正交维度，
并且列出：**同一个平台托管了 DeepSeek、GLM、Kimi**，但联网支持逐模型、逐协议不同
（例如 kimi-k3 在百炼上支持 Responses/Anthropic 的 `web_search`，**不支持** Chat Completions 的 `enable_search`）。

含义：**「用哪个模型」和「能不能联网」不是一回事**，不能用一个 `provider` 字段推断。

## 三、外部参考实现：dsh-free-search

本机已安装 `dsh-free-search@1.0.10`（MIT 许可），DSH 里的 `web_search` / `multi_search` / `research`
就是它，也是本次盘查期间实际使用的搜索后端。它比拾笺复杂得多，但有几处结构性做法值得抄，
也有更多处**不值得抄**——尤其在「只要联网、不要多引擎」这个已确认的范围下。

### 它的结构（五层）

| 层 | 模块 | 做什么 |
|---|---|---|
| 引擎目录 | `engine_meta.js` | 用**正交字段**描述每个引擎：`keyless`（无需凭据）、`optionalKey`（可选凭据换额度）、`setup`（非凭据前置条件：自建实例 / 本地 CLI）、`explicitOnly`（不参与自动路由） |
| 引擎适配 | `serp_engines.js` / `domain_engines.js` / `platform_engines.js` | 每个来源一个适配器；无凭据类靠抓搜索结果页 HTML + `html_extract.js` 解析 + 解跳转链 |
| 路由 | `intent.js` / `multi_policy.js` / `engine_runtime.js` | 按语种与意图选引擎；`multi` 模式并行合并语种池 |
| 失败降级 | `cooldown.js` | 见下 |
| 取正文与防护 | `fetch_provider.js` / `ssrf.js` | 抓页面正文，带 SSRF 防护 |

### 一处值得整篇抄走的设计判断

`engine_meta.js` 的注释记录了一次真实翻车：

> 旧的 `free` 标志声称意思是「免费」，但被读成「无需凭据」，而且与代码不一致：它列了 6 个引擎，
> 实际有 12 个能无凭据运行。`free` 已删除；成本属于额度问题，归文档管。

**一个字段同时承载两个含义，最后两边都不对。** 拾笺现在的 `provider == "deepseek"`
（`commands.rs:598` 与 `AiView.svelte:59`）是同一类错误：`provider` 本该只表示「用哪个模型」，
现在还要表示「能不能联网」。

### 可借鉴（按范围裁过）

| # | 借鉴点 | 对拾笺的具体落点 |
|---|---|---|
| 1 | **能力目录 + 正交字段** | 把后端 `commands.rs:598` 与前端 `AiView.svelte:59` 两处独立判断，统一为一张表，例如 `{ provider, nativeSearch, needsExplicitRequest }`。这是阶段 0 的核心，且能让前后端不可能再不一致 |
| 2 | **`explicitOnly` 这个维度** | 对应「模型可能不搜」：有些厂商/模型必须显式要求才联网。它把「开关开了但没搜」变成一个可解释的状态，而不是看起来像 bug |
| 3 | **失败冷却按凭据计 + 从错误信息解析重置时间** | **触发条件：阶段 1**（同时支持多家才有意义）。阶段 1 接 GLM/Qwen/Kimi 后，每家限流文案不同。它的 `cooldown.js` 支持 `retry-after` / `resets in N` / `reset at <时间戳>`，解析不到才用分类默认值（auth → 整个会话；quota → 45 分钟；bot-wall → 60 秒；transient → 不冷却）；指纹只存哈希 + 末 4 位，不存密钥 |
| 4 | **SSRF 防护，含 NAT64/6to4/Teredo 绕过路径** | **触发条件：阶段 3（已暂缓）**，暂不实现。若让 App 抓用户给的 URL，必须挡住回环、私有网段与云元数据。它还专门处理了「IPv6 地址被网关翻译成 `169.254.169.254`」这条绕过，并把同一道检查挂在重定向上 |
| 5 | **「keyless ≠ zero-config」的措辞纪律** | 提醒文案别把「搜索不要 key」说成「零配置」——拾笺仍然需要 AI 的 key |

### 明确不借鉴（范围决定）

已确认只做「联网搜索能力」。据此以下全部出局：

| 不借 | 理由 |
|---|---|
| 44 个引擎的目录与路由 | 维护、限流与条款风险都跟着引擎数线性增长，与「一个笔记应用能查资料」不匹配 |
| 抓搜索结果页 HTML（ddg / bing） | **违反服务条款的灰区**，且页面改版即失效。拾笺要接的三家都有官方搜索接口 |
| `multi` 并行合并、`rerank` 重排 | 多源才有意义，单源不需要 |
| MinHash 近似去重（`dedupe.js`） | 同上——单源没有需要去重的重复 |
| 垂直 / 平台检索（`domain_engines.js`、`platform_engines.js`） | 那是「在某个站内搜」，与「联网查资料」是两件事 |
| MCP server 形态（`mcp_server.js`） | 已定：对 IT 小白不友好 |
| 485 KB 的 `client.js` | DSH 插件专用 UI，与拾笺无关 |

一句话：**抄它的结构判断，不抄它的规模。**

## 四、四条技术路线

| 路线 | 谁发搜索请求 | 拾笺要写什么 | 与模型厂商的关系 |
|---|---|---|---|
| **A. 厂商服务端工具**（现状） | 服务商 | 每家一个声明适配器 | 锁死该厂商 |
| **B. 应用侧 function calling** | 拾笺自己 | 搜索客户端 + 工具循环 + 抓正文 + 兜底 + 缓存 | **完全无关** |
| **C. 独立搜索 API**（Kimi 式） | 拾笺调厂商搜索接口 | 一次搜索调用 + 结果拼装 | 锁死该厂商的搜索接口 |
| **D. 网关插件**（OpenRouter `:online`） | 网关 | **零** | 与模型无关，但与网关绑定 |

需要说明的是：**路线 B 与 C 在工程上很接近**——都是"拾笺先拿到搜索结果，再组装进上下文"，
区别只在搜索接口由谁提供。所以实现 B 时，C 几乎是附赠的。

### 一条已经不可行的路线：直接调搜索引擎

「为什么不用 Bing / Google / 百度 直接搜？」这个问题有明确答案，而且答案随时间变坏：
**三家的官方原始搜索接口目前都不能用了**——Bing 与 Google 已关停或有明确关停日，百度未见官方开放接口。

| 引擎 | 官方搜索 API 现状 | 证据 |
|---|---|---|
| **Bing** | **2025-08-11 完全下线**，含 Bing Custom Search，不再接受新客户。官方建议改用 Grounding with Bing Search，但那是 Azure AI Agents 内部的能力，不是独立搜索 API——接入要背整套 Azure 智能体框架 | [微软生命周期公告](https://learn.microsoft.com/en-us/lifecycle/announcements/bing-search-api-retirement) |
| **Google** | Custom Search JSON API：**2026-01-20 起对新客户关闭**，**2027-01-01 对所有人关停**。即使今天申请通过，接入代码也会在数周后作废。替代品是**仅限合作伙伴**的全网搜索 API，需审批 | [Google 官方博客](https://programmablesearchengine.googleblog.com/2026/01/updates-to-our-web-search-products.html)，另有 [SearchEngineWatch](https://searchenginewatch.com/google-details-partner-only-search-api-as-custom-search-nears-shutdown/) 与 [PacketStream](https://packetstream.io/custom-search-api-shutdown/) 交叉印证 |
| **百度** | **未查到官方对外开放的网页搜索接口**。对外能力主要走千帆（模型侧，属路线 A 那一类）与商业合作渠道 | 多轮检索仅返回 baidu.com 首页，无 API 文档 |

**行业方向是一致的**：搜索引擎在收缩对外提供的原始结果接口，把搜索能力收进自家 AI 产品
（Bing 导向 Azure AI Agents，Google 导向合作伙伴计划）。这意味着「直接调搜索引擎」不是暂时不便，
而是正在永久退场。

因此路线 A（厂商服务端搜索）不是权宜之计，而是**目前唯一同时满足「稳定」「零配置」「合法」的路径**。

若将来确实需要拾笺自己搜（阶段 3），剩下的选项是**专门的搜索 API 提供商**
（Tavily / Exa / Brave Search API / Serper / 自建 SearXNG）。
**这几家的当前定价与免费额度在本文写作时未核实**，接入前必须查官方定价页——
本文已经用 Bing 与 Google 的案例证明，「某个 API 还活着」这种事不能凭印象判断。

**抓 HTML 仍是不可选项**，理由见第六节。

## 五、规划：三个阶段，每阶段独立可交付

### 阶段 0：透明化与能力表（低成本，建议立即做）

**目标**：让界面说的和实际能力一致，不再出现「开关突然消失」和「以为搜了其实没搜」。

1. `provider == "deepseek"` 抽成能力表函数（如 `search_capability(provider)`），
   而不是散落的字符串比较（现状 `commands.rs:598` 与 `AiView.svelte:59` 是两处独立判断，改一家漏一家）。
2. 非 DeepSeek 时**显示开关但禁用**，附一句说明，而不是隐身。
3. 「联网搜索 N 次」提到显眼位置；**0 次时明确写「本轮未联网」**——让用户知道模型没搜。
4. 设置页说明 `deepseek_read_url`：可以直接贴 URL 让它读。

**验收**：切到非 DeepSeek 服务商时，用户能看懂"为什么没有联网"，而不是以为功能坏了。

### 阶段 1：接入国产厂商（中等成本，收益最大）

按 **GLM → Qwen → Kimi** 顺序，理由是同一条 `/chat/completions` 路径的改动量递增：

| 顺序 | 厂商 | 改动 | 风险 |
|---|---|---|---|
| 1 | 智谱 GLM | `tools` 里换一个结构 | 低。注意其官方 FAQ：函数调用/知识库/联网搜索**三者互斥**，优先级 函数调用 > 知识库 > 联网搜索 |
| 2 | 阿里 Qwen | 请求体加顶层 `enable_search` + `search_options` | 低。注意 `forced_search` 语义，以及不同模型支持度不同 |
| 3 | Kimi | 新增一次 `/v1/tools/search` 调用 + 结果拼装 | 中。这是第一条"拾笺自己搜"的路径，会引入失败兜底问题 |

**不在本阶段**：MiniMax 虽然有服务端 `web_search`，但只支持 Anthropic Messages 与 OpenAI Responses 两条协议，
不在这条 `/chat/completions` 路径上。它属于阶段 2 的成本量级，见第二节的 MiniMax 小节。

每家的共同要求：
- 用**同一个 key**（已验证无需额外配置），不能破坏"零配置"定位
- 搜索失败要明确告诉用户"这次没搜到"，不能假装搜过
- 引用要能渲染（各家返回结构不同，需要各自的解析）

**验收**：用一个非 DeepSeek 的 key，在设置里选好服务商，勾上开关，能拿到带引用的答案。

### 阶段 2：英文用户与 GPT/Claude（可零代码起步）

**零代码路径（建议先做，成本≈文档）**：

在 README 与设置页写明——想用 GPT / Claude 并联网：

```
服务商 : 自定义
baseUrl: https://openrouter.ai/api/v1
模型   : openai/gpt-5.2:online     ← 后缀即开关
```

这条**不需要改一行代码**，因为它是标准 `/chat/completions`，`model` 字段带后缀即可。

必须同时写清的代价：
- 搜索不再免费（网关按搜索传递计费）
- 拾笺读不到搜索次数，**界面不会显示"N 次"**
- 引用能否渲染取决于网关是否返回 `annotations`——**截至本文未核实**
- 多一跳外发方，隐私提示需要更新

**阶段 2 的完整清单**（都需要新协议，成本同量级）：

| 服务商 | 需要的协议 | 备注 |
|---|---|---|
| **OpenAI（完整能力）** | Responses API（`/v1/responses`） | 只有这条能拿到域过滤、来源列表、是否强制搜等控制；`/chat/completions` 那条已实现，但仅限 `gpt-5-search-api` |
| **Anthropic / Claude** | Messages API（`/v1/messages`） | 工具类型 `web_search_20250305`，由 MiniMax 文档间接印证（官方原文仍未读到） |
| **MiniMax** | Responses 或 Messages | 服务端工具 Beta；计费未核实 |

**原生支持（成本高，需先核实文档）**：
OpenAI Responses API 与 Anthropic Messages API 都是**与现有 `/chat/completions` 不同的协议**
（请求体、`system` 位置、`content` 结构、SSE 格式都不同）。拾笺的 `client.rs` 目前只实现一种协议，
加这两条等于再写两套客户端。**动手前提：先拿到官方文档并核实工具参数与返回结构。**

### 阶段 3：应用侧搜索（**已暂缓**）

**产品负责人已确认（2026-12-13）：暂时不考虑本地模型。** 本节保留为备查，不排期、不实现。

这条决定让两件事同时发生：

1. **阶段 3 不再需要。** 只有当用户用 Ollama 这类本地模型时，才没有任何厂商能替他搜；
   既然暂不服务这个场景，**路线 B（引入第三方搜索 API）不必实现**。
   注意：**路线 C 不受影响**——Kimi 那种「调厂商自己的搜索接口」仍在阶段 1 内，
   因为它的搜索由厂商完成，不需要拾笺自己接一个搜索引擎。
2. **借用清单因此分成两类**（见第三节）：**SSRF 防护**的触发条件是「App 自己抓用户给的 URL」，
   随阶段 3 一起暂缓；而**多凭据冷却**的触发条件是「同时支持多家厂商」，属阶段 1，**仍然需要**。

**对本地模型用户的处理**：Ollama 仍可作为**对话**服务商使用，但**没有联网能力**。
界面上必须说清楚这一点（属阶段 0 的能力表），不能让用户以为开了某个开关就能联网。

如果将来改变主意要做，前置条件是：
- **一个**搜索服务（Tavily / Exa 等）与其 key——不做多源
- 工具循环、失败兜底、抓正文；**不做多引擎合并、去重与重排**（见第三节「明确不借鉴」）
- **必须先有 SSRF 防护**，这是安全前置条件，不是优化项
- 与「零配置」定位的冲突说明：这是**可选的进阶配置**，不配也不影响其他功能

## 六、明确不做的事

| 不做 | 理由 |
|---|---|
| **不接 MCP 搜索** | 对 IT 小白最不友好（要装进程、写配置），与「小白也能用起来」的硬标准冲突 |
| **不做"总是自动搜"** | 每轮都搜会明显抬高延迟与费用，而多数提问不需要联网 |
| **不在搜索失败时静默降级** | 用户会误以为答案有外部依据。必须显式说"这次没搜到" |
| **不凭记忆实现任何厂商的协议** | 已有前车之鉴 |
| **不做多引擎聚合** | 已确认：产品只需要「能联网查资料」。多引擎会带来合并、去重、重排、限流与每条来源的条款风险，而用户感知不到差别 |
| **不抓搜索引擎结果页**（ddg / bing 的 HTML） | 违反服务条款的灰区，且页面改版即失效。要接的三家都有官方搜索接口 |
| **不做垂直 / 站内检索** | 那是「在某个站内搜」，与「联网查资料」是两件事，需要时再说 |
| **暂不做本地模型的联网** | 已确认暂不考虑本地模型；Ollama 仍可对话，但没有联网能力，界面上必须说清 |

## 七、风险清单

| 风险 | 表现 | 缓解 |
|---|---|---|
| 各家返回结构不同 | 引用渲染不出、搜索计数读不到 | 每家一个解析器 + 单元测试用真实响应样本 |
| 模型不搜 | 用户以为功能坏了 | 阶段 0 的「本轮未联网」提示 |
| 搜索变慢 | 拖到超时 | 各家分别设超时；联网路径的超时与普通路径分开（现状已是 150s / 60s） |
| 费用与"免费"定位冲突 | DeepSeek 免费、其他收费 | 在 UI 上如实标注，不在文案里含糊 |
| 隐私外发方增加 | 搜索词发给第三方 | 沿用现有"首次外发需确认"机制，按服务商分别确认 |
| 能力判断分散在多处 | 改一家漏一家 | 阶段 0 收敛成单一能力表 |

## 八、决策点（需要产品负责人拍板）

**已定，不再讨论**：范围限定为「让 AI 能联网查资料」，不做多引擎 / 重排 / 垂直检索 / 抓结果页（见第 6 节）。
记录在案，避免后续讨论反复回到「要不要做成搜索引擎」。

1. **是否投入阶段 1**（GLM/Qwen/Kimi）——取决于非 DeepSeek 用户占比
2. **是否接受 OpenRouter 路线**作为英文用户的第一答案——不写代码，但搜索不再免费
3. **是否投入阶段 2 的原生 OpenAI/Anthropic**——需要先解决"拿不到 Anthropic 官方文档"这一事实障碍
4. ~~是否为本地模型用户做阶段 3~~ —— **已定（2026-12-13）：暂不考虑本地模型，阶段 3 暂缓**

## 附：本文的证据边界

- 本仓库行号：`0a9b592` 上重新 grep
- 第三方能力：标注出处的那七条（DeepSeek / GLM / Qwen / Kimi / MiniMax / OpenAI / OpenRouter）经过官方文档核实
- Anthropic / 豆包：**未核实**，本文不对其参数形态作任何断言；
  Anthropic 的工具类型名 `web_search_20250305` 来自 MiniMax 文档的间接印证，标注为「间接」而非「已核实」
- 计费数字来自官方定价页，可能变动，实现前需复核
- 第三节的参考实现：读的是**本机安装的源码** `%USERPROFILE%\.dsh\profiles\desktop\node_modules\dsh-free-search`
  （v1.0.10，MIT），不是 README——GitHub 页面在本次抓取时超时，源码比二手描述更可靠
- 搜索引擎现状（第四节「已不可行」小节）：Bing 依据微软生命周期公告、Google 依据其官方博客并用两家独立报道交叉印证。
  **百度是「未查到」，不是「确认没有」**——本文不断言百度不存在此类接口，只记录本次未找到官方文档
- 专门的搜索 API（Tavily / Exa / Brave / Serper / SearXNG）**定价与可用性未核实**，接入前须查官方定价页
