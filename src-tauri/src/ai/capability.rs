//! What the web-search switch can actually do, per provider, and how to ask for
//! it.
//!
//! This module exists because the same fact used to be written twice —
//! `provider == "deepseek"` in the backend and a `provider === "deepseek"` check
//! in the frontend — so changing one left the other lying.
//!
//! Two things are deliberately kept apart:
//!   * [`search_support`] answers "is the switch meaningful", which the UI shows;
//!   * [`declaration_for`] answers "what goes into the request", which only the
//!     request builder cares about.
//!
//! The declaration has two channels because providers genuinely differ: DeepSeek
//! and 智谱 want a `tools` array, while 百炼 wants top-level body fields and would
//! reject a `tools` entry it does not understand. Modelling only `tools` would
//! have forced Qwen's shape into a hole it does not fit.
//!
//! The field is deliberately not called `free`: an external implementation this
//! project studied removed exactly such a flag after it turned out to mean "no
//! charge" to one reader and "needs no credential" to another.

use serde::Serialize;
use serde_json::{Value, json};

/// Why a provider cannot search. Values are i18n keys, not sentences: the
/// backend has no business holding user-facing copy.
pub const REASON_NOT_NATIVE: &str = "ai.webUnsupportedProvider";
/// A locally hosted model has no search to turn on.
pub const REASON_LOCAL_MODEL: &str = "ai.webUnsupportedLocal";
/// The provider is known to have vision models, but the chosen one is not.
pub const REASON_VISION_MODEL: &str = "ai.visionUnsupportedModel";
/// Nothing is known about this endpoint's vision support, so it is not assumed.
pub const REASON_VISION_PROVIDER: &str = "ai.visionUnsupportedProvider";
/// A local server only sees images when a vision model is pulled.
pub const REASON_VISION_LOCAL: &str = "ai.visionUnsupportedLocal";

/// Who runs the search, which also decides how to ask for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchKind {
    None,
    /// DeepSeek 的服务端工具。
    DeepSeek,
    /// 智谱的服务端工具（带一整套子参数）。
    Zhipu,
    /// 百炼：顶层 `enable_search`，不是 `tools`。
    Qwen,
    /// Kimi：没有服务端工具，拾笺自己先调它的搜索接口。
    Kimi,
    /// OpenAI：只有专用搜索模型认 `web_search_options`。
    OpenAI,
}

/// How to ask one provider for a search. Either channel may be empty.
#[derive(Debug, Default, PartialEq)]
pub struct Declaration {
    /// Server-side tools to put in `tools`. Empty means "do not send `tools`".
    pub tools: Vec<Value>,
    /// Top-level request-body fields. Empty means "send nothing extra".
    pub body: Vec<(&'static str, Value)>,
}

/// The capability of one provider, in the shape the UI needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchSupport {
    /// The provider runs the search on its own servers when we declare tools.
    pub native: bool,
    /// i18n key explaining the gap; empty when `native` is true.
    pub reason: &'static str,
    /// Whether the provider tells us how many searches ran.
    ///
    /// DeepSeek does (`usage.server_tool_use.tool_search`); 智谱 does not - it only
    /// leaves `[来源：ref_N]` markers in the text. Without this flag the UI would
    /// report "no search this round" for a reply that obviously searched.
    pub reports_count: bool,
}

/// 智谱的 OpenAI 兼容基址，例如 `https://open.bigmodel.cn/api/paas/v4`。
fn is_zhipu(base_url: &str) -> bool {
    base_url.to_ascii_lowercase().contains("bigmodel.cn")
}

/// 百炼的 OpenAI 兼容基址，例如
/// `https://dashscope.aliyuncs.com/compatible-mode/v1`。
fn is_dashscope(base_url: &str) -> bool {
    let url = base_url.to_ascii_lowercase();
    url.contains("dashscope") || url.contains("aliyuncs.com/compatible-mode")
}

/// Kimi 的基址，例如 `https://api.moonshot.cn/v1`。
fn is_kimi(base_url: &str) -> bool {
    let url = base_url.to_ascii_lowercase();
    url.contains("moonshot") || url.contains("api.kimi.com")
}

/// OpenAI 唯一支持在 Chat Completions 上搜索的模型族。
///
/// 官方文档写明 Chat Completions「只支持专用搜索模型」：`gpt-4o-search-preview`
/// 一批已于 2026-07-23 关停，剩下的入口就是 `gpt-5-search-api`（可带日期后缀）。
/// 给别的模型发 `web_search_options` 会被拒，所以这里必须按模型名判断。
fn is_openai_search_model(model: &str) -> bool {
    model.to_ascii_lowercase().starts_with("gpt-5-search-api")
}

/// Which server-side search this connection can use.
///
/// The base URL and the model are both part of the answer:
///   * 智谱 and 百炼 are not built-in providers, so people reach them through
///     自定义 plus a URL — provider alone would say "custom" forever;
///   * 百炼 hosts other vendors' models too, and its own support matrix shows
///     that `enable_search` applies to the Qwen family but not to GLM or Kimi
///     models served from the same endpoint. Sending it to the wrong model there
///     is not supported, so the model name has to be checked as well.
pub fn search_kind(provider: &str, base_url: &str, model: &str) -> SearchKind {
    match provider {
        "deepseek" => SearchKind::DeepSeek,
        // 智谱、百炼、月之暗面现在是一等选项，不再要求用户先选「自定义」再粘
        // URL。下面的 URL 判断保留：老配置里 provider 仍是 "custom"，不能因为
        // 界面加了新入口就让它们失去联网。
        "zhipu" => SearchKind::Zhipu,
        "qwen" if model.to_ascii_lowercase().starts_with("qwen") => SearchKind::Qwen,
        "kimi" => SearchKind::Kimi,
        "custom" if is_zhipu(base_url) => SearchKind::Zhipu,
        "custom" if is_dashscope(base_url) && model.to_ascii_lowercase().starts_with("qwen") => {
            SearchKind::Qwen
        }
        "custom" if is_kimi(base_url) => SearchKind::Kimi,
        // 官方端点与本机自建的兼容端点都算：判断依据是「发到哪 + 用哪个模型」。
        "openai" | "custom"
            if is_openai_search_model(model)
                && (provider == "openai"
                    || base_url.to_ascii_lowercase().contains("api.openai.com")) =>
        {
            SearchKind::OpenAI
        }
        _ => SearchKind::None,
    }
}

/// Whether `search_kind` is more than [`SearchKind::None`], with a reason when
/// it isn't.
pub fn search_support(provider: &str, base_url: &str, model: &str) -> SearchSupport {
    match search_kind(provider, base_url, model) {
        SearchKind::None if provider == "ollama" => SearchSupport {
            native: false,
            reason: REASON_LOCAL_MODEL,
            reports_count: false,
        },
        SearchKind::None => SearchSupport {
            native: false,
            reason: REASON_NOT_NATIVE,
            reports_count: false,
        },
        SearchKind::DeepSeek => SearchSupport {
            native: true,
            reason: "",
            reports_count: true,
        },
        // 智谱与百炼都不在回复里给出「搜了几次」，所以界面不能替它们下"没搜"的结论。
        SearchKind::Zhipu | SearchKind::Qwen => SearchSupport {
            native: true,
            reason: "",
            reports_count: false,
        },
        // Kimi 的搜索是我们自己发出去的，搜了几次我们自己知道。
        SearchKind::Kimi => SearchSupport {
            native: true,
            reason: "",
            reports_count: true,
        },
        // OpenAI 的 Chat Completions 搜索不回报次数（不像 DeepSeek 有
        // `server_tool_use.tool_search`），所以界面不能替它下"没搜"的结论。
        SearchKind::OpenAI => SearchSupport {
            native: true,
            reason: "",
            reports_count: false,
        },
    }
}

/// 图片地址的两种写法。
///
/// 智谱是唯一不收 `data:` 前缀的一家：它的 `image_url.url` 要裸 base64。
/// 其余（OpenAI 兼容、DeepSeek、Kimi、百炼、本机 Ollama）都收 `data:` URL。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageUrlStyle {
    DataUrl,
    BareBase64,
}

impl ImageUrlStyle {
    /// 把便签附件产出的 `data:` URL 换成该服务商要的形状。
    pub fn wrap(self, data_url: &str) -> String {
        match self {
            ImageUrlStyle::DataUrl => data_url.to_string(),
            ImageUrlStyle::BareBase64 => data_url.split_once(',').map_or_else(
                || data_url.to_string(),
                |(_meta, payload)| payload.to_string(),
            ),
        }
    }
}

/// The vision (image input) capability of one connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisionSupport {
    pub supported: bool,
    /// i18n key explaining the gap; empty when `supported` is true.
    pub reason: &'static str,
    pub url_style: ImageUrlStyle,
}

/// 谁家的端点，决定用哪套模型名规则。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VisionVendor {
    DeepSeek,
    Zhipu,
    Qwen,
    Kimi,
    OpenAI,
    Local,
}

fn vision_vendor(provider: &str, base_url: &str) -> Option<VisionVendor> {
    match provider {
        "deepseek" => Some(VisionVendor::DeepSeek),
        "zhipu" => Some(VisionVendor::Zhipu),
        "qwen" => Some(VisionVendor::Qwen),
        "kimi" => Some(VisionVendor::Kimi),
        "openai" => Some(VisionVendor::OpenAI),
        "ollama" => Some(VisionVendor::Local),
        // 老配置里智谱/百炼/Kimi 仍是 "custom" + URL，不能因此失去看图。
        "custom" if is_zhipu(base_url) => Some(VisionVendor::Zhipu),
        "custom" if is_dashscope(base_url) => Some(VisionVendor::Qwen),
        "custom" if is_kimi(base_url) => Some(VisionVendor::Kimi),
        "custom" if base_url.to_ascii_lowercase().contains("api.openai.com") => {
            Some(VisionVendor::OpenAI)
        }
        _ => None,
    }
}

/// OpenAI 常规视觉型号。
///
/// `o1-mini` / `o3-mini` 这类小号推理模型收不了图片，给它们发图会被拒；
/// 所以 o 系列要先排除 mini。
fn is_openai_vision_model(model: &str) -> bool {
    if ["gpt-4o", "gpt-4.1", "gpt-4-turbo", "gpt-5", "chatgpt-4o"]
        .iter()
        .any(|prefix| model.starts_with(prefix))
    {
        return true;
    }
    ["o1", "o3", "o4"]
        .iter()
        .any(|family| model.starts_with(family))
        && !model.contains("mini")
}

/// 本机 Ollama 上有视觉能力的模型族。名字里带 tag（`llava:13b`），所以用包含匹配。
const LOCAL_VISION_MODELS: &[&str] = &[
    "llava",
    "bakllava",
    "moondream",
    "minicpm-v",
    "llama3.2-vision",
    "llama3.3-vision",
    "llama4",
    "gemma3",
    "qwen2-vl",
    "qwen2.5-vl",
    "qwen3-vl",
    "pixtral",
    "granite3.2-vision",
];

/// Whether this connection can take images, and how to address them.
///
/// Both the provider and the model take part: 百炼 hosts GLM and Kimi next to
/// Qwen, and DeepSeek's vision lives in one model family only. Assuming "this
/// vendor supports images" would send a picture to a text-only model and come
/// back as a 400 the user cannot act on — so an unsupported pair degrades to
/// text with a readable reason instead.
pub fn vision_support(provider: &str, base_url: &str, model: &str) -> VisionSupport {
    let model = model.trim().to_ascii_lowercase();
    let vendor = vision_vendor(provider, base_url);
    let supported = match vendor {
        Some(VisionVendor::DeepSeek) => model.starts_with("deepseek-flash"),
        Some(VisionVendor::Zhipu) => model.starts_with("glm-4v"),
        // 百炼的视觉型号是 qwen-vl 家族（`qwen-vl-max`、`qwen2.5-vl-72b`…）。
        Some(VisionVendor::Qwen) => model.starts_with("qwen") && model.contains("vl"),
        Some(VisionVendor::Kimi) => true,
        Some(VisionVendor::OpenAI) => is_openai_vision_model(&model),
        Some(VisionVendor::Local) => LOCAL_VISION_MODELS
            .iter()
            .any(|family| model.contains(family)),
        None => false,
    };
    if !supported {
        let reason = match vendor {
            None => REASON_VISION_PROVIDER,
            Some(VisionVendor::Local) => REASON_VISION_LOCAL,
            Some(_) => REASON_VISION_MODEL,
        };
        return VisionSupport {
            supported: false,
            reason,
            url_style: ImageUrlStyle::DataUrl,
        };
    }
    VisionSupport {
        supported: true,
        reason: "",
        url_style: match vendor {
            Some(VisionVendor::Zhipu) => ImageUrlStyle::BareBase64,
            _ => ImageUrlStyle::DataUrl,
        },
    }
}

/// The request additions to send, per provider.
///
/// Every shape here is copied from the provider's own documentation rather than
/// inferred; this project has already paid for guessing at an API.
pub fn declaration_for(kind: SearchKind) -> Declaration {
    match kind {
        SearchKind::None => Declaration::default(),
        SearchKind::DeepSeek => Declaration {
            tools: vec![
                json!({"type": "deepseek_web_search", "name": "deepseek_web_search"}),
                json!({"type": "deepseek_read_url", "name": "deepseek_read_url"}),
            ],
            body: Vec::new(),
        },
        // 智谱文档示例：`enable` / `search_result` / `count` 都是字符串而不是布尔或数字。
        // `search_pro` 是多引擎协作档位（0.03 元/次），比 `search_std`（0.01）贵，
        // 但空结果率明显更低——对一个「帮我查一下」的按钮来说，空结果比多花两分钱糟。
        SearchKind::Zhipu => Declaration {
            tools: vec![json!({
                "type": "web_search",
                "web_search": {
                    "enable": "True",
                    "search_engine": "search_pro",
                    "search_result": "True",
                    "count": "5",
                }
            })],
            body: Vec::new(),
        },
        // 百炼只声明 `enable_search`：这是文档里明确写着的那一个开关。
        // `search_options` 的子字段（策略、强制搜索等）本文没有逐字取到 schema，
        // 按「不凭记忆实现第三方 API」的规矩先不写——默认策略已经能搜。
        SearchKind::Qwen => Declaration {
            tools: Vec::new(),
            body: vec![("enable_search", json!(true))],
        },
        // Kimi 不需要在聊天请求里声明任何东西：搜索发生在调用它之前。
        SearchKind::Kimi => Declaration::default(),
        // OpenAI 的 Chat Completions 搜索是顶层字段，不是 tools。
        SearchKind::OpenAI => Declaration {
            tools: Vec::new(),
            body: vec![("web_search_options", json!({}))],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEEPSEEK_URL: &str = "https://api.deepseek.com/v1";
    const ZHIPU_URL: &str = "https://open.bigmodel.cn/api/paas/v4";
    const DASHSCOPE_URL: &str = "https://dashscope.aliyuncs.com/compatible-mode/v1";

    #[test]
    fn only_providers_with_an_adapter_claim_search() {
        assert!(search_support("deepseek", DEEPSEEK_URL, "deepseek-chat").native);
        assert!(search_support("custom", ZHIPU_URL, "glm-4-air").native);
        assert!(search_support("custom", DASHSCOPE_URL, "qwen-plus").native);
        for (provider, base, model) in [
            ("openai", "https://api.openai.com/v1", "gpt-4o"),
            (
                "siliconflow",
                "https://api.siliconflow.cn/v1",
                "deepseek-ai/DeepSeek-V3",
            ),
            ("ollama", "http://localhost:11434/v1", "llama3"),
            ("custom", "https://example.com/v1", "anything"),
        ] {
            assert!(
                !search_support(provider, base, model).native,
                "{provider} must not claim search until its adapter exists"
            );
        }
    }

    #[test]
    fn every_unsupported_provider_carries_a_reason() {
        for (provider, base) in [
            ("openai", ""),
            ("siliconflow", ""),
            ("custom", ""),
            ("", ""),
        ] {
            let support = search_support(provider, base, "");
            assert!(!support.native);
            assert!(!support.reason.is_empty(), "{provider} must explain itself");
        }
    }

    #[test]
    fn a_local_model_says_so_instead_of_blaming_the_provider() {
        let local = search_support("ollama", "http://localhost:11434/v1", "llama3");
        assert_eq!(local.reason, REASON_LOCAL_MODEL);
        let remote = search_support("openai", "https://api.openai.com/v1", "gpt-4o");
        assert_eq!(remote.reason, REASON_NOT_NATIVE);
    }

    #[test]
    fn a_custom_endpoint_is_matched_by_address_not_by_provider_name() {
        assert_eq!(
            search_kind(
                "custom",
                "https://open.bigmodel.cn/api/paas/v4",
                "glm-4-air"
            ),
            SearchKind::Zhipu
        );
        assert_eq!(
            search_kind("custom", "https://dashboard.example.com/v1", "x"),
            SearchKind::None
        );
        assert_eq!(
            search_kind(
                "custom",
                "https://Open.BigModel.CN/api/paas/v4",
                "glm-4-air"
            ),
            SearchKind::Zhipu
        );
    }

    #[test]
    fn dashscope_needs_a_qwen_model_because_it_hosts_other_vendors_too() {
        // 同一个端点上也跑 GLM 与 Kimi，`enable_search` 对它们不受支持。
        assert_eq!(
            search_kind("custom", DASHSCOPE_URL, "qwen-plus"),
            SearchKind::Qwen
        );
        assert_eq!(
            search_kind("custom", DASHSCOPE_URL, "glm-5.2"),
            SearchKind::None
        );
        assert_eq!(
            search_kind("custom", DASHSCOPE_URL, "kimi-k3"),
            SearchKind::None
        );
        // 大小写不应影响判断。
        assert_eq!(
            search_kind("custom", DASHSCOPE_URL, "Qwen-Max"),
            SearchKind::Qwen
        );
    }

    #[test]
    fn zhipu_tools_use_strings_because_their_docs_do() {
        let declared = declaration_for(SearchKind::Zhipu);
        assert_eq!(declared.tools.len(), 1);
        let web = &declared.tools[0]["web_search"];
        assert_eq!(web["enable"], json!("True"));
        assert_eq!(web["search_result"], json!("True"));
        assert_eq!(web["count"], json!("5"));
        assert_eq!(declared.tools[0]["type"], json!("web_search"));
        assert!(declared.body.is_empty());
    }

    /// The three vendors are selectable by name now, so the id alone has to
    /// answer: a user who picks 智谱 must get the switch without the URL
    /// having to rescue them.
    #[test]
    fn a_vendor_id_is_recognised_without_its_url() {
        assert_eq!(search_kind("zhipu", "", "glm-4-air"), SearchKind::Zhipu);
        assert_eq!(search_kind("kimi", "", "kimi-k3"), SearchKind::Kimi);
        assert_eq!(search_kind("qwen", "", "qwen-plus"), SearchKind::Qwen);
        // 百炼的 enable_search 只覆盖 Qwen 家族：同一端点上的 GLM 模型拿不到开关。
        assert_eq!(search_kind("qwen", "", "glm-4-air"), SearchKind::None);
        assert!(search_support("zhipu", "", "glm-4-air").native);
        assert!(search_support("kimi", "", "kimi-k3").native);
        assert!(search_support("qwen", "", "qwen-plus").native);
    }

    #[test]
    fn deepseek_declares_two_tools_and_nobody_else_declares_ours() {
        let deepseek = declaration_for(SearchKind::DeepSeek);
        assert_eq!(deepseek.tools.len(), 2);
        assert_eq!(deepseek.tools[0]["type"], json!("deepseek_web_search"));
        assert_eq!(deepseek.tools[1]["type"], json!("deepseek_read_url"));
        let none = declaration_for(SearchKind::None);
        assert!(none.tools.is_empty() && none.body.is_empty());
    }

    #[test]
    fn qwen_asks_with_a_body_field_and_no_tools() {
        let declared = declaration_for(SearchKind::Qwen);
        // 百炼不认我们给 DeepSeek 写的那些 tools，发了会 400。
        assert!(declared.tools.is_empty());
        assert_eq!(declared.body.len(), 1);
        assert_eq!(declared.body[0].0, "enable_search");
        assert_eq!(declared.body[0].1, json!(true));
    }

    #[test]
    fn only_a_provider_that_reports_counts_may_be_called_silent() {
        assert!(search_support("deepseek", DEEPSEEK_URL, "deepseek-chat").reports_count);
        assert!(!search_support("custom", ZHIPU_URL, "glm-4-air").reports_count);
        assert!(!search_support("custom", DASHSCOPE_URL, "qwen-plus").reports_count);
        assert!(!search_support("ollama", "http://localhost:11434/v1", "llama3").reports_count);
    }

    #[test]
    fn kimi_searches_by_itself_so_its_declaration_is_empty() {
        let kind = search_kind("custom", "https://api.moonshot.cn/v1", "kimi-k3");
        assert_eq!(kind, SearchKind::Kimi);
        // 搜索发生在调用聊天之前，聊天请求里不需要声明任何东西。
        let declared = declaration_for(kind);
        assert!(declared.tools.is_empty() && declared.body.is_empty());
        // 但它是能搜的，而且次数由我们自己掌握。
        let support = search_support("custom", "https://api.moonshot.cn/v1", "kimi-k3");
        assert!(support.native);
        assert!(support.reports_count);
    }

    #[test]
    fn openai_search_needs_the_dedicated_model_not_just_the_provider() {
        // 只有专用搜索模型认 `web_search_options`。
        assert_eq!(
            search_kind("openai", "https://api.openai.com/v1", "gpt-5-search-api"),
            SearchKind::OpenAI
        );
        // 带日期后缀的同一族也算。
        assert_eq!(
            search_kind(
                "openai",
                "https://api.openai.com/v1",
                "gpt-5-search-api-2025-10-01"
            ),
            SearchKind::OpenAI
        );
        // 普通模型不行：给它发这个字段会被拒。
        assert_eq!(
            search_kind("openai", "https://api.openai.com/v1", "gpt-6.3-astra"),
            SearchKind::None
        );
        // 名字对但打到别人家的端点，也不是 OpenAI。
        assert_eq!(
            search_kind("custom", "https://example.com/v1", "gpt-5-search-api"),
            SearchKind::None
        );
    }

    #[test]
    fn openai_asks_with_web_search_options_and_no_tools() {
        let declared = declaration_for(SearchKind::OpenAI);
        assert!(declared.tools.is_empty());
        assert_eq!(declared.body.len(), 1);
        assert_eq!(declared.body[0].0, "web_search_options");
        // 文档里的写法就是一个空对象。
        assert_eq!(declared.body[0].1, json!({}));
    }

    #[test]
    fn openai_does_not_report_a_search_count_so_the_ui_must_stay_quiet() {
        let support = search_support("openai", "https://api.openai.com/v1", "gpt-5-search-api");
        assert!(support.native);
        assert!(!support.reports_count);
    }

    const KIMI_URL: &str = "https://api.moonshot.cn/v1";

    #[test]
    fn vision_is_decided_by_model_as_well_as_provider() {
        // DeepSeek: vision only in the flash family.
        assert!(vision_support("deepseek", DEEPSEEK_URL, "deepseek-flash").supported);
        assert!(!vision_support("deepseek", DEEPSEEK_URL, "deepseek-chat").supported);
        // 智谱: glm-4v* only.
        assert!(vision_support("zhipu", ZHIPU_URL, "glm-4v-plus").supported);
        assert!(vision_support("zhipu", "", "GLM-4V").supported);
        assert!(!vision_support("zhipu", ZHIPU_URL, "glm-4-air").supported);
        // 百炼: the qwen-vl family, not every qwen.
        assert!(vision_support("qwen", DASHSCOPE_URL, "qwen-vl-max").supported);
        assert!(vision_support("qwen", DASHSCOPE_URL, "qwen2.5-vl-72b-instruct").supported);
        assert!(!vision_support("qwen", DASHSCOPE_URL, "qwen-plus").supported);
        // A GLM model served from 百炼 is still not a vision model.
        assert!(!vision_support("qwen", DASHSCOPE_URL, "glm-4-air").supported);
        // Kimi does take images.
        assert!(vision_support("kimi", KIMI_URL, "kimi-k3").supported);
        // OpenAI: regular vision models yes, the mini reasoning models no.
        assert!(vision_support("openai", "https://api.openai.com/v1", "gpt-4o").supported);
        assert!(vision_support("openai", "https://api.openai.com/v1", "gpt-5.1").supported);
        assert!(!vision_support("openai", "https://api.openai.com/v1", "o1-mini").supported);
        // Custom gateways are not assumed to see anything.
        assert!(!vision_support("custom", "https://example.com/v1", "whatever").supported);
        assert!(!vision_support("siliconflow", "https://api.siliconflow.cn/v1", "x").supported);
    }

    #[test]
    fn a_custom_endpoint_is_recognised_by_address_for_vision_too() {
        assert!(vision_support("custom", ZHIPU_URL, "glm-4v-flash").supported);
        assert!(vision_support("custom", DASHSCOPE_URL, "qwen-vl-plus").supported);
        assert!(vision_support("custom", KIMI_URL, "moonshot-v1-8k-vision-preview").supported);
        assert!(vision_support("custom", "https://api.openai.com/v1", "gpt-4o-mini").supported);
    }

    #[test]
    fn a_local_server_needs_a_pulled_vision_model() {
        assert!(vision_support("ollama", "http://localhost:11434/v1", "llava:13b").supported);
        assert!(vision_support("ollama", "http://localhost:11434/v1", "qwen2.5-vl:7b").supported);
        let text_only = vision_support("ollama", "http://localhost:11434/v1", "llama3.1");
        assert!(!text_only.supported);
        assert_eq!(text_only.reason, REASON_VISION_LOCAL);
    }

    #[test]
    fn every_unsupported_vision_pair_carries_a_reason() {
        let model = vision_support("deepseek", DEEPSEEK_URL, "deepseek-chat");
        assert!(!model.supported);
        assert_eq!(model.reason, REASON_VISION_MODEL);
        let provider = vision_support("custom", "https://example.com/v1", "anything");
        assert_eq!(provider.reason, REASON_VISION_PROVIDER);
        assert!(
            vision_support("kimi", KIMI_URL, "kimi-k3")
                .reason
                .is_empty()
        );
    }

    #[test]
    fn zhipu_takes_bare_base64_and_everyone_else_takes_a_data_url() {
        let data_url = "data:image/png;base64,QUJD";
        let zhipu = vision_support("zhipu", ZHIPU_URL, "glm-4v-plus").url_style;
        assert_eq!(zhipu, ImageUrlStyle::BareBase64);
        assert_eq!(zhipu.wrap(data_url), "QUJD");
        // DeepSeek / Kimi / 百炼 / OpenAI / Ollama keep the `data:` prefix.
        for (provider, base, model) in [
            ("deepseek", DEEPSEEK_URL, "deepseek-flash"),
            ("kimi", KIMI_URL, "kimi-k3"),
            ("qwen", DASHSCOPE_URL, "qwen-vl-max"),
            ("openai", "https://api.openai.com/v1", "gpt-4o"),
            ("ollama", "http://localhost:11434/v1", "llava"),
        ] {
            let style = vision_support(provider, base, model).url_style;
            assert_eq!(style, ImageUrlStyle::DataUrl, "{provider}");
            assert_eq!(style.wrap(data_url), data_url);
        }
    }
}
