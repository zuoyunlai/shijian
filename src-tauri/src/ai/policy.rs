//! 外发策略：一条便签能否发往第三方 AI 的唯一判定入口。
//!
//! 之前 `rag_allowed`、`note_send_gate`、`is_blocked_secret`、`similar_citations`
//! 各写一遍「锁定 / 加密 / 密钥 / 空正文」的组合判断，规则一旦分散就会漏项
//! （审计 A4/A5/A6/A9 都是这么漏出来的）。现在普通上下文、RAG、相似便签、
//! 巡检、分类、采集理解、翻译与语义索引都只调用本模块，新增入口也必须走这里。
//!
//! 超长正文不在这里拒绝：正文按 [`MAX_NOTE_CHARS`] 截断后再发，太长而无法
//! 截断的入口（如整篇翻译）用 [`over_limit`] 自己给出提示。

use crate::core::NoteRecord;
use crate::settings::AiSettings;

/// 单条便签正文最多带入的字符数。
pub const MAX_NOTE_CHARS: usize = 6000;
/// 一次请求所有便签正文合计最多带入的字符数。
pub const MAX_TOTAL_CHARS: usize = 12000;

/// 保险箱锁定时拒绝外发的原话。
pub const LOCKED_REFUSAL: &str = "保险箱已锁定，无法使用该便签";
/// 加密便签未获显式允许时拒绝外发的原话。
pub const ENCRYPTED_REFUSAL: &str = "该便签已加密；如需发送，请在设置中允许 AI 处理加密便签";
/// 密钥便签拒绝外发的原话。
pub const SECRET_REFUSAL: &str =
    "该便签被标记为密钥，默认不会发往 AI；如需使用，请先取消密钥标记或改为其它分类";
/// 空正文拒绝外发的原话。
pub const EMPTY_REFUSAL: &str = "便签内容为空";

/// 一次外发判定的结果。拒绝原因同时决定给用户看的原话。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    /// 可以发送。
    Admitted,
    /// 保险箱锁定，正文不可读。
    Locked,
    /// 加密便签，且本次没有允许发送加密内容。
    EncryptedNotAllowed,
    /// 未加密的密钥便签（显式标记、有效分类或正文像密钥）。
    Secret,
    /// 正文为空或只有空白。
    Empty,
}

impl Admission {
    /// 是否放行。
    pub fn is_admitted(self) -> bool {
        matches!(self, Admission::Admitted)
    }

    /// 拒绝的原话；放行时为 `None`。
    pub fn refusal(self) -> Option<&'static str> {
        match self {
            Admission::Admitted => None,
            Admission::Locked => Some(LOCKED_REFUSAL),
            Admission::EncryptedNotAllowed => Some(ENCRYPTED_REFUSAL),
            Admission::Secret => Some(SECRET_REFUSAL),
            Admission::Empty => Some(EMPTY_REFUSAL),
        }
    }
}

/// 一次请求的外发策略。只记录「是否允许加密便签」这一个开关，其余判定是固定的。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutboundPolicy {
    allow_encrypted: bool,
}

impl OutboundPolicy {
    /// 从设置里的开关构造。`false` 是默认值：加密便签不外发。
    pub const fn new(allow_encrypted: bool) -> Self {
        Self { allow_encrypted }
    }

    /// 从 AI 设置读取，所有命令层都用这个构造，避免各处手抄字段名。
    pub fn from_settings(ai: &AiSettings) -> Self {
        Self::new(ai.allow_encrypted)
    }

    /// 判定一条便签能否外发。次序即优先级：锁定优先于一切，其次加密，再密钥，
    /// 最后空正文。
    pub fn admit(self, record: &NoteRecord) -> Admission {
        if record.locked {
            return Admission::Locked;
        }
        if record.encrypted && !self.allow_encrypted {
            return Admission::EncryptedNotAllowed;
        }
        // 加密便签的分类恒为 secret，正文又不可读：密钥判断只对未加密便签做，
        // 否则「允许加密便签」这个开关永远不生效。
        if is_blocked_secret(record) {
            return Admission::Secret;
        }
        // Metadata leaves the machine together with the body (titles go into
        // every prompt; classification/capture also send the source URL), so
        // the same secret rules must cover them. A token pasted in a title or
        // embedded in a URL query string is just as much a credential.
        let title_secret = record
            .note
            .source_title
            .as_deref()
            .is_some_and(|title| is_secret(false, "", title));
        let url_secret = record
            .note
            .source_url
            .as_deref()
            .is_some_and(url_carries_secret);
        if title_secret || url_secret {
            return Admission::Secret;
        }
        if record.body.trim().is_empty() {
            return Admission::Empty;
        }
        Admission::Admitted
    }

    /// 是否放行（只看结论、不解释原因时用）。
    pub fn admits(self, record: &NoteRecord) -> bool {
        self.admit(record).is_admitted()
    }

    /// 命令层闸门：拒绝时返回可直接展示给用户的原因。
    pub fn gate(self, record: &NoteRecord) -> Result<(), String> {
        match self.admit(record) {
            Admission::Admitted => Ok(()),
            refused => Err(refused.refusal().unwrap_or_default().to_string()),
        }
    }
}

/// 正文层的密钥判断：显式标记、有效分类与本地分类器三者任一命中即视为密钥。
///
/// 分类覆盖到 `note` 也不能把闸门关掉：正文本身像密钥（token、私钥块）时
/// 仍然不外发。
pub(crate) fn is_secret(secret: bool, category: &str, body: &str) -> bool {
    secret
        || category == "secret"
        || crate::classify::classify(body) == crate::classify::Category::Secret
}

/// 未加密的密钥便签不得外发。加密便签由 `allow_encrypted` 单独管。
pub(crate) fn is_blocked_secret(record: &NoteRecord) -> bool {
    !record.encrypted && is_secret(record.note.secret, &record.category, &record.body)
}

/// Whether a source URL carries credential-like material: a known token shape
/// anywhere in it, userinfo in the authority, or a query parameter whose name
/// is a common credential key (`token`, `api_key`, `sig`, `password`, …).
///
/// A URL is never sent raw: [`sanitize_outbound_url`] strips userinfo, query
/// and fragment first. This predicate is the gate for "this note's URL looks
/// sensitive, so do not send it to a third party at all".
pub(crate) fn url_carries_secret(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Some((_, rest)) = trimmed.split_once("://") else {
        return false;
    };
    // `classify` treats a whole bare URL as `Link` before looking for tokens,
    // so scan the part after the scheme (not itself a bare URL) instead.
    if is_secret(false, "", rest) {
        return true;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return true;
    }
    let Some((_, query)) = rest.split_once('?') else {
        return false;
    };
    let query = query.split('#').next().unwrap_or(query);
    query.split('&').any(|pair| {
        let key = pair
            .split('=')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        matches!(
            key.as_str(),
            "token"
                | "access_token"
                | "refresh_token"
                | "id_token"
                | "key"
                | "api_key"
                | "apikey"
                | "access_key"
                | "secret"
                | "client_secret"
                | "password"
                | "passwd"
                | "pwd"
                | "sig"
                | "signature"
                | "auth"
                | "authorization"
                | "credential"
                | "credentials"
                | "session"
                | "session_id"
        )
    })
}

/// What may leave the machine as a source link: `scheme://host[:port]/path`
/// with userinfo, query string and fragment removed. Returns `None` for
/// non-http(s) values.
pub(crate) fn sanitize_outbound_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let host = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    if host.is_empty() {
        return None;
    }
    let remainder = &rest[authority_end..];
    let path_end = remainder.find(['?', '#']).unwrap_or(remainder.len());
    let path = &remainder[..path_end];
    Some(format!("{}://{}{}", scheme, host, path))
}

/// 把单条便签正文截到 [`MAX_NOTE_CHARS`] 再喂给模型。巡检 / 分类 / 摘要等单条
/// 请求直接把整段 `&body` 塞进提示，超长便签会撑爆上下文或被服务端截断；统一走
/// 这里，与 `context::build_context` 的截断规则保持一致。
pub fn truncate_for_prompt(body: &str) -> String {
    body.chars().take(MAX_NOTE_CHARS).collect()
}

/// 正文是否超出单条上限。需要整篇处理的入口（整篇翻译）据此拒绝，而不是悄悄
/// 只翻译前 6000 字。
pub fn over_limit(body: &str) -> bool {
    body.chars().nth(MAX_NOTE_CHARS).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(locked: bool, encrypted: bool, secret: bool, body: &str) -> NoteRecord {
        NoteRecord {
            rel_path: "notes/x.md".into(),
            note: crate::note::Note {
                secret,
                ..Default::default()
            },
            body: body.into(),
            category: if secret {
                "secret".into()
            } else {
                "note".into()
            },
            encrypted,
            locked,
            body_hash: None,
        }
    }

    #[test]
    fn the_policy_enumerates_locked_encrypted_secret_and_empty_notes() {
        for allow in [false, true] {
            let policy = OutboundPolicy::new(allow);
            // 锁定优先于一切：允许加密便签也救不回来。
            assert_eq!(
                policy.admit(&record(true, false, false, "body")),
                Admission::Locked
            );
            assert_eq!(
                policy.admit(&record(true, true, false, "body")),
                Admission::Locked
            );
            // 加密便签只由开关决定；密钥判断对加密便签恒为 false，不叠加。
            let encrypted = policy.admit(&record(false, true, false, "body"));
            assert_eq!(
                encrypted,
                if allow {
                    Admission::Admitted
                } else {
                    Admission::EncryptedNotAllowed
                }
            );
            // 密钥便签无论如何都不外发（显式标记、分类与正文三种来源）。
            assert_eq!(
                policy.admit(&record(
                    false,
                    false,
                    true,
                    "ghp_abcdefghijklmnopqrstuvwx1234567890"
                )),
                Admission::Secret
            );
            assert_eq!(
                policy.admit(&record(
                    false,
                    false,
                    false,
                    "ghp_abcdefghijklmnopqrstuvwx1234567890"
                )),
                Admission::Secret,
                "正文像密钥时，分类写成 note 也不能放行"
            );
            // 空正文（含只有空白）拒绝。
            assert_eq!(
                policy.admit(&record(false, false, false, "  \n ")),
                Admission::Empty
            );
            assert_eq!(
                policy.admit(&record(false, false, false, "plain")),
                Admission::Admitted
            );
        }
    }

    #[test]
    fn an_overlong_body_is_cut_at_the_limit_instead_of_refused() {
        let overlong = "x".repeat(MAX_NOTE_CHARS + 100);
        assert!(over_limit(&overlong));
        let policy = OutboundPolicy::default();
        assert!(policy.admits(&record(false, false, false, &overlong)));
        let carried = truncate_for_prompt(&overlong);
        assert_eq!(carried.chars().count(), MAX_NOTE_CHARS);
        // 正好等于上限不算超长。
        let exact = "y".repeat(MAX_NOTE_CHARS);
        assert!(!over_limit(&exact));
        assert_eq!(truncate_for_prompt(&exact).chars().count(), MAX_NOTE_CHARS);
    }

    #[test]
    fn the_gate_reports_the_reason_the_user_sees() {
        let policy = OutboundPolicy::new(false);
        assert_eq!(
            policy.gate(&record(true, true, false, "body")),
            Err(LOCKED_REFUSAL.to_string())
        );
        assert_eq!(
            policy.gate(&record(false, true, false, "body")),
            Err(ENCRYPTED_REFUSAL.to_string())
        );
        assert_eq!(
            policy.gate(&record(false, false, true, "token")),
            Err(SECRET_REFUSAL.to_string())
        );
        assert_eq!(
            policy.gate(&record(false, false, false, "")),
            Err(EMPTY_REFUSAL.to_string())
        );
        assert_eq!(policy.gate(&record(false, false, false, "plain")), Ok(()));
    }

    #[test]
    fn secrets_in_title_or_source_url_are_blocked_too() {
        let policy = OutboundPolicy::default();
        let mut rec = record(false, false, false, "clean body");
        rec.note.source_title = Some("ghp_abcdefghijklmnopqrstuvwx1234567890".into());
        assert_eq!(policy.admit(&rec), Admission::Secret);

        let mut rec = record(false, false, false, "clean body");
        rec.note.source_title = Some("普通标题".into());
        rec.note.source_url = Some("https://example.com/a?access_token=abc123".into());
        assert_eq!(policy.admit(&rec), Admission::Secret);

        let mut rec = record(false, false, false, "clean body");
        rec.note.source_url = Some("https://example.com/article?utm_source=feed".into());
        assert_eq!(policy.admit(&rec), Admission::Admitted);
    }

    #[test]
    fn outbound_urls_lose_userinfo_query_and_fragment() {
        assert_eq!(
            sanitize_outbound_url("https://user:pw@example.com:8443/a/b?token=x#part").as_deref(),
            Some("https://example.com:8443/a/b")
        );
        assert_eq!(
            sanitize_outbound_url("https://example.com").as_deref(),
            Some("https://example.com")
        );
        assert!(sanitize_outbound_url("file:///etc/passwd").is_none());
        assert!(sanitize_outbound_url("javascript:alert(1)").is_none());
    }
}
