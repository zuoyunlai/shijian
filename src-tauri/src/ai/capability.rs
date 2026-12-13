//! What the web-search switch can actually do, per provider, and how to ask for
//! it.
//!
//! This module exists because the same fact used to be written twice —
//! `provider == "deepseek"` in the backend and a `provider === "deepseek"` check
//! in the frontend — so changing one left the other lying.
//!
//! Two things are deliberately kept apart:
//!   * [`search_support`] answers "is the switch meaningful", which the UI shows;
//!   * [`tools_for`] answers "what do I put in `tools`", which only the request
//!     builder cares about.
//!
//! The field is deliberately not called `free`: an external implementation this
//! project studied removed exactly such a flag after it turned out to mean "no
//! charge" to one reader and "needs no credential" to another.

use serde::Serialize;
use serde_json::{json, Value};

/// Why a provider cannot search. Values are i18n keys, not sentences: the
/// backend has no business holding user-facing copy.
pub const REASON_NOT_NATIVE: &str = "ai.webUnsupportedProvider";
/// A locally hosted model has no search to turn on.
pub const REASON_LOCAL_MODEL: &str = "ai.webUnsupportedLocal";

/// Who runs the search, which is also which tool shape to declare.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchKind {
    None,
    /// DeepSeek 的服务端工具。
    DeepSeek,
    /// 智谱的服务端工具（带一整套子参数）。
    Zhipu,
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

/// Which server-side search this connection can use.
///
/// The base URL is part of the answer because 智谱 isn't one of the built-in
/// providers: users reach it through 自定义 + a URL, so provider alone would say
/// "custom" forever and the switch could never turn on.
pub fn search_kind(provider: &str, base_url: &str) -> SearchKind {
    match provider {
        "deepseek" => SearchKind::DeepSeek,
        "custom" if is_zhipu(base_url) => SearchKind::Zhipu,
        _ => SearchKind::None,
    }
}

/// Whether `search_kind` is more than [`SearchKind::None`], with a reason when
/// it isn't.
pub fn search_support(provider: &str, base_url: &str) -> SearchSupport {
    match search_kind(provider, base_url) {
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
        SearchKind::Zhipu => SearchSupport {
            native: true,
            reason: "",
            reports_count: false,
        },
    }
}

/// The `tools` array to declare, per provider.
///
/// Both shapes are copied from the providers' own documentation rather than
/// inferred; this project has already paid for guessing at an API.
pub fn tools_for(kind: SearchKind) -> Vec<Value> {
    match kind {
        SearchKind::None => Vec::new(),
        SearchKind::DeepSeek => vec![
            json!({"type": "deepseek_web_search", "name": "deepseek_web_search"}),
            json!({"type": "deepseek_read_url", "name": "deepseek_read_url"}),
        ],
        // 智谱文档示例：`enable` / `search_result` / `count` 都是字符串而不是布尔或数字。
        // `search_pro` 是多引擎协作档位（0.03 元/次），比 `search_std`（0.01）贵，
        // 但空结果率明显更低——对一个“帮我查一下”的按钮来说，空结果比多花两分钱糟。
        SearchKind::Zhipu => vec![json!({
            "type": "web_search",
            "web_search": {
                "enable": "True",
                "search_engine": "search_pro",
                "search_result": "True",
                "count": "5",
            }
        })],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_providers_with_an_adapter_claim_search() {
        assert!(search_support("deepseek", "https://api.deepseek.com/v1").native);
        assert!(search_support("custom", "https://open.bigmodel.cn/api/paas/v4").native);
        for (provider, base) in [
            ("openai", "https://api.openai.com/v1"),
            ("siliconflow", "https://api.siliconflow.cn/v1"),
            ("ollama", "http://localhost:11434/v1"),
            ("custom", "https://example.com/v1"),
        ] {
            assert!(
                !search_support(provider, base).native,
                "{provider} must not claim search until its adapter exists"
            );
        }
    }

    #[test]
    fn every_unsupported_provider_carries_a_reason() {
        for (provider, base) in [("openai", ""), ("siliconflow", ""), ("custom", ""), ("", "")] {
            let support = search_support(provider, base);
            assert!(!support.native);
            assert!(!support.reason.is_empty(), "{provider} must explain itself");
        }
    }

    #[test]
    fn a_local_model_says_so_instead_of_blaming_the_provider() {
        assert_eq!(
            search_support("ollama", "http://localhost:11434/v1").reason,
            REASON_LOCAL_MODEL
        );
        assert_eq!(
            search_support("openai", "https://api.openai.com/v1").reason,
            REASON_NOT_NATIVE
        );
    }

    #[test]
    fn a_custom_endpoint_is_matched_by_address_not_by_provider_name() {
        // 用户把智谱地址填进「自定义」时，能力必须认出来。
        assert_eq!(
            search_kind("custom", "https://open.bigmodel.cn/api/paas/v4"),
            SearchKind::Zhipu
        );
        // 反过来，随便一个自定义地址不能被误判。
        assert_eq!(
            search_kind("custom", "https://api.example.com/v1"),
            SearchKind::None
        );
        // 大小写不应影响判断。
        assert_eq!(
            search_kind("custom", "https://Open.BigModel.CN/api/paas/v4"),
            SearchKind::Zhipu
        );
    }

    #[test]
    fn only_a_provider_that_reports_counts_may_be_called_silent() {
        // DeepSeek 报次数，所以「0 次」是真的没搜；智谱不报，界面不能替它下结论。
        assert!(search_support("deepseek", "https://api.deepseek.com/v1").reports_count);
        assert!(!search_support("custom", "https://open.bigmodel.cn/api/paas/v4").reports_count);
        assert!(!search_support("ollama", "http://localhost:11434/v1").reports_count);
    }

    #[test]
    fn zhipu_tools_use_strings_because_their_docs_do() {
        let tools = tools_for(SearchKind::Zhipu);
        assert_eq!(tools.len(), 1);
        let web = &tools[0]["web_search"];
        // 文档示例里 enable / search_result / count 都是字符串；写成布尔会被拒。
        assert_eq!(web["enable"], json!("True"));
        assert_eq!(web["search_result"], json!("True"));
        assert_eq!(web["count"], json!("5"));
        assert_eq!(tools[0]["type"], json!("web_search"));
    }

    #[test]
    fn deepseek_declares_two_tools_and_nobody_else_declares_ours() {
        let deepseek = tools_for(SearchKind::DeepSeek);
        assert_eq!(deepseek.len(), 2);
        assert_eq!(deepseek[0]["type"], json!("deepseek_web_search"));
        assert_eq!(deepseek[1]["type"], json!("deepseek_read_url"));
        assert!(tools_for(SearchKind::None).is_empty());
    }
}
