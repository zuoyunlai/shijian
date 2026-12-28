//! 密钥形状识别：把「像凭据的文本」从普通正文里挑出来。
//!
//! 精度优先于召回：漏判会让真密钥随 AI 请求发出去，误判会让一条普通便签
//! 被当成密钥（不索引、不外发）。所以每条规则都需要**强信号**，并且每条
//! 规则都配了反例测试——反例比正例更重要，它证明规则不会把普通文字吃掉。
//!
//! 与 [`crate::classify`] 的分工：本模块只回答「这段文本里有没有像凭据的
//! 东西」，不做分类决策（链接 / 密钥 / 便签），优先级由 classify 决定。
//! classify 自己那条宽松的「整行随机串」规则保留不动，本模块是**叠加**的
//! 一层更精确的形状识别，不是替换。

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// 一个命中的凭据形状。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    /// PEM 私钥块（`-----BEGIN … PRIVATE KEY-----`）。
    PrivateKey,
    /// 厂商固定前缀的 token（GitHub / OpenAI / Anthropic / AWS / Slack …）。
    VendorToken,
    /// JWT：三段 base64url，头部解出 JSON 且含 `alg`。
    Jwt,
    /// `Authorization: Bearer <token>`。
    BearerToken,
    /// 带凭据标签的赋值（`password: xxx`、`API_KEY=xxx`、`密码：xxx`）。
    Assignment,
    /// 整段就是一个高熵随机串。
    HighEntropy,
}

impl SecretKind {
    /// 中文名，给日志与设置页用。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn as_str(self) -> &'static str {
        match self {
            SecretKind::PrivateKey => "私钥块",
            SecretKind::VendorToken => "厂商令牌",
            SecretKind::Jwt => "JWT",
            SecretKind::BearerToken => "Bearer 令牌",
            SecretKind::Assignment => "凭据赋值",
            SecretKind::HighEntropy => "高熵字符串",
        }
    }
}

/// 文本长于这个值就不看了：便签正文可以很长，逐行扫长文本没有意义，
/// 而真正像凭据的东西总是短小的一段。
const MAX_SCAN_BYTES: usize = 64 * 1024;

/// 检测文本中第一个像凭据的形状；没有则返回 `None`。
pub fn detect(text: &str) -> Option<SecretKind> {
    if text.len() > MAX_SCAN_BYTES {
        return None;
    }
    if pem_block(text) {
        return Some(SecretKind::PrivateKey);
    }
    for line in text.lines() {
        if let Some(kind) = line_hit(line) {
            return Some(kind);
        }
    }
    if high_entropy(text.trim()) {
        return Some(SecretKind::HighEntropy);
    }
    None
}

/// 一行里是否有凭据形状。
#[cfg_attr(not(test), allow(dead_code))]
pub fn line_has_secret(line: &str) -> bool {
    line_hit(line).is_some()
}

/// 逐行判定。
fn line_hit(line: &str) -> Option<SecretKind> {
    if let Some(kind) = tokens(line).find_map(vendor_token) {
        return Some(kind);
    }
    if bearer(line) {
        return Some(SecretKind::BearerToken);
    }
    if assignment(line) {
        return Some(SecretKind::Assignment);
    }
    None
}

/// PEM 私钥块：必须同时有 `BEGIN … PRIVATE KEY-----` 与 `END`。
///
/// 只看 `BEGIN` 会把公钥也当成私钥（公钥不敏感），所以两头都要。
fn pem_block(text: &str) -> bool {
    let Some(start) = text.find("-----BEGIN ") else {
        return false;
    };
    let rest = &text[start..];
    let banner_end = rest.find('\n').unwrap_or(rest.len());
    if !rest[..banner_end].contains("PRIVATE KEY-----") {
        return false;
    }
    match rest.find("-----END ") {
        Some(index) => rest[index..].contains("-----"),
        None => false,
    }
}

/// 凭据可能出现的字符集：字母数字加 URL/base64 常见符号。
fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '/' | '=')
}

/// 一行按非 token 字符切出来的候选片段。
fn tokens(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !is_token_char(c))
        .map(|t| t.trim_end_matches(['.', ',']))
        .filter(|t| t.len() >= 16)
}

/// 全部字符都满足条件，且非空。
fn all(s: &str, ok: impl Fn(char) -> bool) -> bool {
    !s.is_empty() && s.chars().all(ok)
}

/// ASCII 字母数字。
fn alnum(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

/// 单词字符：字母数字加下划线与连字符。
fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// 最长的一段连续 ASCII 字母数字（连字符会打断）。
///
/// 连字符分词是为了不让 `sk-ant-api03-…` 的整体长度掩盖掉中间真正随机的
/// 那一段：分段后的最长段仍要够长，才是随机生成的凭据而不是有规律的串。
fn longest_alnum_run(s: &str) -> usize {
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .map(str::len)
        .max()
        .unwrap_or(0)
}

/// 出现了哪几类字符：大写 / 小写 / 数字。
fn classes(s: &str) -> (bool, bool, bool) {
    (
        s.chars().any(|c| c.is_ascii_uppercase()),
        s.chars().any(|c| c.is_ascii_lowercase()),
        s.chars().any(|c| c.is_ascii_digit()),
    )
}

/// 厂商固定前缀的 token。
///
/// 每个前缀都带自己的长度与字符类要求：光有前缀不够，租户键、示例键与
/// 旧格式键的长度与字符分布都不一样，凑齐了才是真凭据。
fn vendor_token(token: &str) -> Option<SecretKind> {
    if let Some(rest) = token.strip_prefix("sk-ant-")
        && rest.len() >= 32
        && all(rest, word)
        && longest_alnum_run(rest) >= 16
    {
        return Some(SecretKind::VendorToken);
    }
    if let Some(rest) = token.strip_prefix("sk-") {
        let (upper, lower, digit) = classes(rest);
        if rest.len() >= 32
            && all(rest, word)
            && longest_alnum_run(rest) >= 16
            && upper
            && lower
            && digit
        {
            return Some(SecretKind::VendorToken);
        }
    }
    for prefix in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
        if let Some(rest) = token.strip_prefix(prefix)
            && rest.len() >= 30
            && all(rest, alnum)
        {
            return Some(SecretKind::VendorToken);
        }
    }
    if let Some(rest) = token.strip_prefix("github_pat_")
        && rest.len() >= 40
        && all(rest, |c| alnum(c) || c == '_')
    {
        return Some(SecretKind::VendorToken);
    }
    if let Some(rest) = token.strip_prefix("glpat-")
        && rest.len() >= 20
        && all(rest, word)
    {
        return Some(SecretKind::VendorToken);
    }
    for prefix in ["xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-"] {
        if let Some(rest) = token.strip_prefix(prefix)
            && rest.len() >= 20
            && all(rest, |c| alnum(c) || c == '-')
            && classes(rest).2
        {
            return Some(SecretKind::VendorToken);
        }
    }
    for prefix in ["AKIA", "ASIA"] {
        if let Some(rest) = token.strip_prefix(prefix)
            && rest.len() == 16
            && all(rest, |c| c.is_ascii_uppercase() || c.is_ascii_digit())
        {
            return Some(SecretKind::VendorToken);
        }
    }
    if let Some(rest) = token.strip_prefix("AIza")
        && rest.len() == 35
        && all(rest, word)
    {
        return Some(SecretKind::VendorToken);
    }
    if jwt(token) {
        return Some(SecretKind::Jwt);
    }
    None
}

/// JWT：三段 base64url，头部解出来是含 `alg` 的 JSON。
fn jwt(token: &str) -> bool {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3
        || !parts[0].starts_with("eyJ")
        || parts[0].len() < 10
        || parts[1].len() < 10
    {
        return false;
    }
    if !parts.iter().all(|p| all(p, word)) {
        return false;
    }
    URL_SAFE_NO_PAD
        .decode(parts[0])
        .ok()
        .and_then(|h| String::from_utf8(h).ok())
        .is_some_and(|h| h.trim_start().starts_with('{') && h.contains("\"alg\""))
}

/// `Bearer <token>`。
fn bearer(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let Some(at) = lower.find("bearer ") else {
        return false;
    };
    let value = line[at + "bearer ".len()..]
        .trim()
        .trim_matches(['"', '\'', ',']);
    value.len() >= 20 && all(value, is_token_char) && longest_alnum_run(value) >= 12
}

/// 凭据标签词表（英文）：标签归一化后必须以其中一个结尾。
///
/// 用「结尾」而不是「相等」，是为了接住 `DB_PASSWORD`、`my_api_key` 这类
/// 带前缀的写法。
const CREDENTIAL_LABELS: [&str; 13] = [
    "password",
    "passwd",
    "pwd",
    "secret",
    "token",
    "apikey",
    "accesskey",
    "secretkey",
    "privatekey",
    "clientsecret",
    "authtoken",
    "accesstoken",
    "refreshtoken",
];

/// 凭据标签词表（中文）：标签必须以其中一个结尾。
///
/// 拾笺的正文以中文为主，`密码：…` `密钥：…` 是最常见的写法，不认中文
/// 就等于漏掉了本地用户最常记的那种凭据。
const CREDENTIAL_LABELS_ZH: [&str; 8] = [
    "密码",
    "口令",
    "密钥",
    "令牌",
    "凭证",
    "凭据",
    "私钥",
    "授权码",
];

/// 占位符：写了等于没写的值，不算凭据。
const PLACEHOLDERS: [&str; 10] = [
    "xxxx",
    "****",
    "changeme",
    "your",
    "example",
    "placeholder",
    "redacted",
    "dummy",
    "sample",
    "todo",
];

/// 标签与值之间的分隔符：等号、冒号与全角冒号。
const SEPARATORS: [char; 3] = ['=', ':', '：'];

/// 带凭据标签的赋值。
///
/// 标签必须在行首到分隔符之间、且以凭据词结尾；值必须像一个凭据：
/// 至少 8 个字符、无空白、含足够多的 ASCII 字母数字、不是占位符、不是引用
/// 其它变量或 URL。
///
/// 「像凭据」里的 ASCII 字母数字下限是拾笺自己的本地化取舍：中文笔记里
/// `密码：我的生日` 是正常句子，没有随机字母数字的它不该被判成密钥；而
/// `password: hunter2fixture` 有，就该判。
fn assignment(line: &str) -> bool {
    // 分隔符可能是多字节的（`：`），所以按**字符**找位置再切，不能用
    // `str::find` 的字节索引直接切片——那会切在字符中间。
    let Some(at) = line
        .char_indices()
        .find(|(_, c)| SEPARATORS.contains(c))
        .map(|(i, c)| (i, c.len_utf8()))
    else {
        return false;
    };
    let raw_label = line[..at.0].trim();
    let raw_label = raw_label.strip_prefix("export ").unwrap_or(raw_label);
    let label = raw_label.trim_matches(['"', '\'']);
    if label.is_empty() || label.len() > 64 {
        return false;
    }
    if !label_ends_with_credential(label) {
        return false;
    }
    let value = line[at.0 + at.1..]
        .trim()
        .trim_end_matches([',', ';'])
        .trim_matches(['"', '\'']);
    value_looks_like_secret(value)
}

/// 标签是否以凭据词结尾（英文或中文）。
fn label_ends_with_credential(label: &str) -> bool {
    if CREDENTIAL_LABELS_ZH.iter().any(|w| label.ends_with(w)) {
        return true;
    }
    // 英文标签：去掉非字母数字再小写，于是 `API_KEY` 与 `api-key` 都归一到
    // `apikey`。
    let normalized: String = label
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    !normalized.is_empty() && CREDENTIAL_LABELS.iter().any(|w| normalized.ends_with(w))
}

/// 一个值是否像一个凭据。
fn value_looks_like_secret(value: &str) -> bool {
    if value.len() < 8 || value.len() > 4096 {
        return false;
    }
    // 空白与控制字符：凭据不会带空格。
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    // 至少 3 个 ASCII 字母数字：中文句子（含中文标点）不满足。
    if value.chars().filter(|c| c.is_ascii_alphanumeric()).count() < 3 {
        return false;
    }
    let first = value.chars().next().unwrap_or('\0');
    // 变量引用、模板占位、URL 都不是凭据本身。
    if matches!(
        first,
        '<' | '$' | '{' | '[' | '%' | '(' | '`' | '“' | '‘' | '「' | '『'
    ) {
        return false;
    }
    if value.contains("://") {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    if PLACEHOLDERS.iter().any(|p| lower.contains(p)) {
        return false;
    }
    // 全是同一个字符：`aaaaaaaa` 这种不是凭据。
    !value.chars().all(|c| c == first)
}

/// 整段文本就是一个高熵随机串。
///
/// 与 classify 里那条「整行随机串」不同：这里要求大小写数字三类齐全、
/// 熵足够高、长度有上限，所以长段落的 base64 数据不会被误判。
fn high_entropy(text: &str) -> bool {
    if !(32..=512).contains(&text.len()) || !all(text, is_token_char) {
        return false;
    }
    let count = |f: fn(&char) -> bool| text.chars().filter(f).count();
    if count(char::is_ascii_uppercase) < 3
        || count(char::is_ascii_lowercase) < 3
        || count(char::is_ascii_digit) < 3
    {
        return false;
    }
    let mut freq = [0usize; 128];
    for b in text.bytes() {
        freq[b as usize] += 1;
    }
    let len = text.len() as f64;
    let entropy: f64 = freq
        .iter()
        .filter(|&&n| n > 0)
        .map(|&n| {
            let p = n as f64 / len;
            -p * p.log2()
        })
        .sum();
    entropy >= 4.2
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试里的假凭据在运行时拼出来，源码里不留任何长得像凭据的字面量，
    /// 免得扫描器把测试文件当成事故。
    fn fake(len: usize) -> String {
        "Fx7kQ2mZp9LwR4tYv8NbC3hJ6dGs1aE5"
            .chars()
            .cycle()
            .take(len)
            .collect()
    }

    fn kind(text: &str) -> Option<SecretKind> {
        detect(text)
    }

    #[test]
    fn detects_vendor_tokens() {
        let cases = [
            (format!("sk-proj-{}", fake(40)), SecretKind::VendorToken),
            (
                format!("sk-ant-api03-{}", fake(40)),
                SecretKind::VendorToken,
            ),
            (format!("ghp_{}", fake(36)), SecretKind::VendorToken),
            (format!("github_pat_{}", fake(60)), SecretKind::VendorToken),
            (format!("glpat-{}", fake(20)), SecretKind::VendorToken),
            (
                "xoxb-1234-5678-abcdEFGHijkl".to_string(),
                SecretKind::VendorToken,
            ),
            (
                format!("AKIA{}", "FAKE0FIXTURE0KEY"),
                SecretKind::VendorToken,
            ),
            (format!("AIza{}", fake(35)), SecretKind::VendorToken),
        ];
        for (token, expected) in cases {
            assert_eq!(kind(&format!(" {token}\n")), Some(expected), "{token}");
            // 嵌在句子里也一样命中，且不吞掉前后文。
            assert_eq!(kind(&format!("用 {token} 试试")), Some(expected));
        }
    }

    #[test]
    fn detects_pem_jwt_and_bearer() {
        let pem = format!(
            "-----BEGIN OPENSSH PRIVATE KEY-----\n{}\n-----END OPENSSH PRIVATE KEY-----",
            fake(64)
        );
        assert_eq!(kind(&format!("note\n{pem}")), Some(SecretKind::PrivateKey));

        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(r#"{"sub":"fixture"}"#);
        let jwt = format!("{header}.{payload}.{}", fake(43));
        assert_eq!(kind(&jwt), Some(SecretKind::Jwt));

        let bearer = format!("Authorization: Bearer {}", fake(40));
        assert_eq!(kind(&bearer), Some(SecretKind::BearerToken));
    }

    #[test]
    fn detects_labelled_assignments_in_english_and_chinese() {
        for line in [
            "DB_PASSWORD=Fixture-Value-123",
            "export API_TOKEN='q8Lr2fixture'",
            "\"client_secret\": \"zz9fixture00\",",
            "password: hunter2fixture",
            "密码：j8Kd92pzQa",
            "密钥：Tf83ndKslw",
        ] {
            assert_eq!(
                kind(line),
                Some(SecretKind::Assignment),
                "should detect: {line}"
            );
        }
    }

    #[test]
    fn detects_a_whole_body_of_high_entropy() {
        let body = format!("{}{}", fake(24), "0123456789");
        assert_eq!(kind(&body), Some(SecretKind::HighEntropy));
    }

    #[test]
    fn ordinary_text_is_not_a_secret() {
        let public_pem = format!(
            "-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----",
            fake(64)
        );
        for text in [
            "task-list for tomorrow",
            "Remember to ask-for the token in the meeting",
            "max_tokens: 4096",
            "password: ",
            "PASSWORD=${DB_PASSWORD}",
            "api_key = \"xxxxxxxxxxxxxxxx\"",
            "token_url=https://auth.example.test/oauth/token",
            "password=changeme123",
            "secret: ********",
            "https://example.test/a/very/long/path/with/many/segments/2024",
            "3f786850e387550fdab836ed7e6dc881de23001b",
            "6f1c2e8a-0b4d-4c6e-9a7f-1d2e3f4a5b6c",
            "ThisIsAVeryLongJavaClassNameFactoryBeanImpl",
            "eyJhbGciOi is not a full token",
            "Bearer of bad news",
            "port=8080\n你好",
            "普通的一段中文笔记，里面没有任何密钥。",
            "密码：我的生日",
            "口令：不要告诉别人",
            &public_pem,
        ] {
            assert_eq!(kind(text), None, "false positive: {text}");
        }
    }

    #[test]
    fn a_chinese_sentence_with_a_credential_word_is_not_a_secret() {
        // 中文标签 + 中文值：标签对了，但值不是凭据。
        assert_eq!(kind("密码：我的生日"), None);
        assert_eq!(kind("令牌：明天开会用"), None);
        // 中文标签 + 真凭据：命中。
        assert_eq!(kind("密码：j8Kd92pzQa"), Some(SecretKind::Assignment));
    }

    #[test]
    fn line_check_matches_detect_for_single_lines() {
        assert!(line_has_secret(&format!("token ghp_{}", fake(36))));
        assert!(!line_has_secret("just a normal line"));
    }

    #[test]
    fn every_kind_has_a_readable_name() {
        // 名字会进设置页与日志，不能为空也不能重复。
        let names: Vec<&str> = [
            SecretKind::PrivateKey,
            SecretKind::VendorToken,
            SecretKind::Jwt,
            SecretKind::BearerToken,
            SecretKind::Assignment,
            SecretKind::HighEntropy,
        ]
        .iter()
        .map(|kind| kind.as_str())
        .collect();
        assert!(names.iter().all(|name| !name.is_empty()));
        assert_eq!(
            names.len(),
            names.iter().collect::<std::collections::HashSet<_>>().len()
        );
    }
}
