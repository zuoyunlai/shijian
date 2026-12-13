//! What the web-search switch can actually do, per provider.
//!
//! This exists because the same fact used to be written twice —
//! `provider == "deepseek"` in the backend and a `provider === "deepseek"` check
//! in the frontend — so changing one left the other lying. The catalogue is the
//! only place that answers "can this provider search", and the frontend reads
//! the answer off `AiStatus` instead of recomputing it.
//!
//! The field is deliberately not called `free`: an external implementation this
//! project studied removed exactly such a flag after it turned out to mean "no
//! charge" to one reader and "needs no credential" to another.

use serde::Serialize;

/// Why a provider cannot search. Values are i18n keys, not sentences: the
/// backend has no business holding user-facing copy.
pub const REASON_NOT_NATIVE: &str = "ai.webUnsupportedProvider";
/// A locally hosted model has no search to turn on.
pub const REASON_LOCAL_MODEL: &str = "ai.webUnsupportedLocal";

/// The capability of one provider, in the shape the UI needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchSupport {
    /// The provider runs the search on its own servers when we declare tools.
    pub native: bool,
    /// i18n key explaining the gap; empty when `native` is true.
    pub reason: &'static str,
}

impl SearchSupport {
    const fn yes() -> Self {
        Self {
            native: true,
            reason: "",
        }
    }

    const fn no(reason: &'static str) -> Self {
        Self {
            native: false,
            reason,
        }
    }
}

/// Whether `provider` can answer with its own server-side web search.
///
/// Adding a provider here is one line, and it is the only line: that is the
/// point of the table. Nothing implements a provider yet except DeepSeek, and a
/// provider is only added here once its adapter exists — claiming support
/// without an adapter would put a switch on screen that does nothing.
pub fn search_support(provider: &str) -> SearchSupport {
    match provider {
        "deepseek" => SearchSupport::yes(),
        // Ollama runs on this machine; there is no server to search for it.
        "ollama" => SearchSupport::no(REASON_LOCAL_MODEL),
        // Gateways and OpenAI-compatible endpoints may or may not search, but
        // they do not expose a tool we can declare, so the switch cannot do
        // anything here. They can still search when the model slug asks for it
        // (OpenRouter's `:online`), which is why the UI says "not here" rather
        // than "never".
        _ => SearchSupport::no(REASON_NOT_NATIVE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deepseek_is_the_only_provider_with_native_search_today() {
        assert!(search_support("deepseek").native);
        for other in ["openai", "siliconflow", "custom", "ollama"] {
            assert!(
                !search_support(other).native,
                "{other} must not claim search until its adapter exists"
            );
        }
    }

    #[test]
    fn every_unsupported_provider_carries_a_reason() {
        for provider in ["openai", "siliconflow", "custom", "ollama", ""] {
            let support = search_support(provider);
            assert!(!support.native);
            assert!(
                !support.reason.is_empty(),
                "{provider} must explain why the switch is disabled"
            );
        }
    }

    #[test]
    fn a_local_model_says_so_instead_of_blaming_the_provider() {
        assert_eq!(search_support("ollama").reason, REASON_LOCAL_MODEL);
        assert_eq!(search_support("openai").reason, REASON_NOT_NATIVE);
    }
}
