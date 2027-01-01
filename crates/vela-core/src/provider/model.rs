use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireApi {
    OpenAiChat,
    OpenAiResponses,
    AnthropicMessages,
}

impl WireApi {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiChat => "openai_chat",
            Self::OpenAiResponses => "openai_responses",
            Self::AnthropicMessages => "anthropic_messages",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "openai_chat" => Some(Self::OpenAiChat),
            "openai_responses" => Some(Self::OpenAiResponses),
            "anthropic_messages" => Some(Self::AnthropicMessages),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_input: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_output: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_cache_read: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub wire_api: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    pub api_key_configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_header: Option<String>,
    #[serde(default)]
    pub extra_headers: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub extra_query: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub extra_body: serde_json::Value,
    pub send_reasoning: bool,
    pub models: Vec<ModelInfo>,
    pub status: String,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInput {
    pub name: String,
    pub base_url: String,
    pub wire_api: String,
    #[serde(default)]
    pub preset: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub auth_header: Option<String>,
    #[serde(default)]
    pub extra_headers: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub extra_query: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub extra_body: serde_json::Value,
    #[serde(default)]
    pub send_reasoning: bool,
    #[serde(default)]
    pub models: Vec<ModelInfo>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSelection {
    pub provider_id: String,
    pub model_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTestResult {
    pub status: String,
    pub latency_ms: u64,
    pub models: Vec<String>,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSecret {
    pub provider_id: String,
    pub api_key: Option<String>,
}

impl Provider {
    pub fn wire(&self) -> Option<WireApi> {
        WireApi::parse(&self.wire_api)
    }

    pub fn find_model(&self, model_id: &str) -> Option<&ModelInfo> {
        self.models.iter().find(|model| model.id == model_id)
    }
}

pub fn requires_reasoning_echo(base_url: &str) -> bool {
    let lower = base_url.to_ascii_lowercase();
    lower.contains("api.deepseek.com")
        || lower.contains("api.moonshot.cn")
        || lower.contains("api.moonshot.ai")
}

fn is_loopback_authority(authority: &str) -> bool {
    // 存量配置可能含 userinfo（正常保存已被 normalize_base_url 拒绝）：
    // 先剥掉 userinfo 再判主机，避免把 userinfo 里的 127.* 误认成回环主机。
    let authority = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    let host = if let Some(rest) = authority.strip_prefix('[') {
        rest.split(']').next().unwrap_or(rest)
    } else {
        authority
            .rsplit_once(':')
            .map(|(host, _)| host)
            .unwrap_or(authority)
    };
    if host.eq_ignore_ascii_case("localhost") || host.eq_ignore_ascii_case("::1") {
        return true;
    }
    // 127.0.0.0/8 严格四段十进制：每段 0..=255、无前导零，
    // 127.999.999.999 一类非法地址不算回环（不靠下游拒绝兜底）。
    let octets: Vec<&str> = host.split('.').collect();
    octets.len() == 4
        && octets[0] == "127"
        && octets.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 3
                && (part.len() == 1 || !part.starts_with('0'))
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && part.parse::<u16>().is_ok_and(|value| value <= 255)
        })
}

pub fn normalize_base_url(raw: &str, wire: WireApi) -> anyhow::Result<String> {
    let value = raw.trim().trim_end_matches('/');
    anyhow::ensure!(!value.is_empty(), "接口地址不能为空");
    anyhow::ensure!(
        !value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace()),
        "接口地址不能包含空白或控制字符"
    );
    let full_suffix = match wire {
        WireApi::OpenAiChat => "/chat/completions",
        WireApi::OpenAiResponses => "/responses",
        WireApi::AnthropicMessages => "/v1/messages",
    };
    let value = value.strip_suffix(full_suffix).unwrap_or(value);
    let value = match wire {
        WireApi::OpenAiResponses => value.strip_suffix("/chat/completions").unwrap_or(value),
        WireApi::AnthropicMessages => value
            .strip_suffix("/chat/completions")
            .or_else(|| value.strip_suffix("/responses"))
            .unwrap_or(value),
        WireApi::OpenAiChat => value
            .strip_suffix("/responses")
            .or_else(|| value.strip_suffix("/messages"))
            .unwrap_or(value),
    };
    let value = value
        .strip_suffix("/v1/messages")
        .or_else(|| value.strip_suffix("/messages"))
        .unwrap_or(value);
    anyhow::ensure!(
        value.starts_with("https://") || value.starts_with("http://"),
        "接口地址必须以 http:// 或 https:// 开头"
    );
    anyhow::ensure!(
        !value.contains(['?', '#']),
        "接口地址不能包含 Query 或 Fragment，附加参数请单独配置"
    );
    let authority = value
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .unwrap_or_default();
    anyhow::ensure!(!authority.contains('@'), "接口地址不能包含用户名或密码");
    anyhow::ensure!(
        !authority.is_empty()
            && authority.chars().all(|ch| {
                ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | ':' | '[' | ']')
            }),
        "接口地址主机名无效"
    );
    if let Some((_, port)) = authority.rsplit_once(':') {
        anyhow::ensure!(
            !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()),
            "接口地址端口无效"
        );
    }
    if wire == WireApi::AnthropicMessages && !value.ends_with("/v1") {
        return Ok(format!("{value}/v1/"));
    }
    Ok(format!("{value}/"))
}

/// 非回环明文 HTTP（局域网/公网 http://）判定：这类地址上任何凭据都会明文传输。
fn is_remote_plain_http(base_url: &str) -> bool {
    let lower = base_url.to_ascii_lowercase();
    if !lower.starts_with("http://") {
        return false;
    }
    let authority = lower
        .split_once("://")
        .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
        .unwrap_or_default();
    !is_loopback_authority(authority)
}

/// extra 字段名长度上限：合法参数名（如 enable_thinking、anthropic-beta）
/// 远短于此；超长字段名更像把密钥/编码数据藏进键名，直接拒绝。
const MAX_EXTRA_FIELD_NAME_LEN: usize = 128;

/// extra 字段名本身是否疑似凭据：键名同样会明文落库、回前端并随请求发送，
/// 不能只查值。所有层级的 body 键名与 extra_headers / extra_query 键名
/// 共用本判定：凭据类名称（secret_key）、可识别密钥形态（secret_value，
/// 如 sk-…、ghp_…，含加前缀段藏进键名的变体，见 secret_value_in_name）
/// 或超长，一律拒绝。裸随机串作键名无法可靠判定，
/// 属残留取舍（远程明文下字符串值已结构性拒绝，键名仍有此残留）。
fn extra_field_name_is_secret(name: &str) -> bool {
    name.len() > MAX_EXTRA_FIELD_NAME_LEN || secret_key(name) || secret_value_in_name(name)
}

/// 字段名任意位置的可识别密钥形态：secret_value 的前缀判定锚定开头，
/// 只查整个名字会放过加一个前缀段的变体（x-sk-live-…、my_ghp_…、
/// a.github_pat_…）。故对每个分隔符（任意非字母数字字符）之后的后缀
/// 再跑 secret_value，任意分隔位置都覆盖；无分隔符拼接（xsk-live-…）
/// 只查长特征前缀的 contains，短前缀不做裸 contains，避免误杀
/// task-force / disk-io（sk-）、task_force（sk_）、chf_rate（hf_）
/// 一类合法字段名。裸 sk-… 无分隔拼接且不带 live/proj/ant 等长特征
/// 的形态与 task-force 结构上不可区分，属残留取舍。
fn secret_value_in_name(name: &str) -> bool {
    if secret_value(name) {
        return true;
    }
    for (index, ch) in name.char_indices() {
        if !ch.is_ascii_alphanumeric() && secret_value(&name[index + ch.len_utf8()..]) {
            return true;
        }
    }
    let lower = name.to_ascii_lowercase();
    const EMBEDDED: &[&str] = &[
        "sk-live-",
        "sk_live_",
        "sk-test-",
        "sk_test_",
        "sk-proj-",
        "sk-ant-",
        "rk_live_",
        "rk_test_",
        "whsec_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxr-",
        "xoxs-",
        "xapp-",
        "ya29.",
        "-----begin",
    ];
    EMBEDDED.iter().any(|needle| lower.contains(needle))
}

/// 错误信息里展示字段名时脱敏：疑似密钥/超长的字段名不回显，
/// 避免经 test_provider 等路径把密钥原文写入 DB reason。
fn display_extra_name(name: &str) -> &str {
    if extra_field_name_is_secret(name) {
        "（字段名已隐藏）"
    } else {
        name
    }
}

/// 远程明文 HTTP 下 extra_body 是否只含非字符串参数：凭据必然是字符串，
/// 数字/布尔参数（如 enable_thinking、temperature）无法携带凭据，可保留；
/// 字段名也必须是普通标识符且不得疑似凭据，避免把密钥藏进字段名
/// （如 {"sk-live-…": false}）。
fn extra_body_has_only_plain_params(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(object) => object.iter().all(|(name, child)| {
            !name.is_empty()
                && !extra_field_name_is_secret(name)
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
                && extra_body_has_only_plain_params(child)
        }),
        serde_json::Value::Array(items) => items.iter().all(extra_body_has_only_plain_params),
        serde_json::Value::String(_) => false,
        _ => true,
    }
}

/// 明文 HTTP 只在本机回环地址允许携带密钥，避免 API Key 经局域网/公网泄露。
/// 远程明文 HTTP 一律拒绝非空 extra_headers / extra_query：不靠名称或值嗅探
/// 判断里面有没有凭据（Cookie、裸密钥等变体无法靠名单穷举），结构性关闭；
/// extra_body 同理只允许非字符串参数。extra 字段会明文落库并回前端，
/// 疑似凭据应走 API Key 栏（keyring）+ HTTPS/回环。
pub fn validate_plain_http_credentials(
    base_url: &str,
    has_credentials: bool,
    extra_headers: &serde_json::Map<String, serde_json::Value>,
    extra_query: &serde_json::Map<String, serde_json::Value>,
    extra_body: &serde_json::Value,
) -> anyhow::Result<()> {
    if !is_remote_plain_http(base_url) {
        return Ok(());
    }
    anyhow::ensure!(
        !has_credentials,
        "明文 HTTP 地址仅允许本机回环携带 API Key，远程地址请使用 HTTPS 或清空 API Key"
    );
    anyhow::ensure!(
        extra_headers.is_empty(),
        "远程明文 HTTP 不允许携带附加请求头（其中可能包含凭据，且会明文发送、落库并回前端）：请改用 HTTPS、本机回环地址，或清空附加请求头；密钥请通过 HTTPS/回环 + API Key 栏配置"
    );
    anyhow::ensure!(
        extra_query.is_empty(),
        "远程明文 HTTP 不允许携带附加 Query（其中可能包含凭据，且会明文发送、落库并回前端）：请改用 HTTPS、本机回环地址，或清空附加 Query；密钥请通过 HTTPS/回环 + API Key 栏配置"
    );
    anyhow::ensure!(
        extra_body_has_only_plain_params(extra_body),
        "远程明文 HTTP 的附加请求体只允许数字/布尔等非字符串参数（字符串参数可能包含凭据，且会明文发送、落库并回前端）：请改用 HTTPS、本机回环地址，或移除字符串参数"
    );
    Ok(())
}

/// 发送前统一校验：存量旧配置（保存时规则更宽松）也不能继续把疑似凭据
/// 明文发出去。保存、WSL 同步、取密钥与 transport 发送共用同一套规则。
pub(crate) fn validate_provider_for_send(
    provider: &Provider,
    api_key: Option<&str>,
) -> anyhow::Result<()> {
    // 纵深防御：存量 base_url 若含 userinfo（正常保存不可达），发送前拒绝，
    // 不让 URL 内嵌凭据随请求发出，也不让回环判定被 userinfo 干扰。
    let authority = provider
        .base_url
        .split_once("://")
        .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
        .unwrap_or_default();
    anyhow::ensure!(
        !authority.contains('@'),
        "接口地址不能包含用户名或密码，请重新保存提供商配置"
    );
    validate_plain_http_credentials(
        &provider.base_url,
        api_key.is_some_and(|key| !key.trim().is_empty()),
        &provider.extra_headers,
        &provider.extra_query,
        &provider.extra_body,
    )?;
    validate_extra_json(
        &provider.extra_headers,
        &provider.extra_query,
        &provider.extra_body,
    )?;
    validate_auth_header(provider.auth_header.as_deref())
}

fn validate_header_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub fn validate_auth_header(name: Option<&str>) -> anyhow::Result<()> {
    if let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) {
        anyhow::ensure!(validate_header_token(name), "自定义鉴权头名称无效");
        // 鉴权头名同样明文落库并回前端，不能把密钥本身填进头名栏：
        // 限长 + 可识别密钥形态（含加前缀段变体）拒绝。不查 secret_key，
        // x-api-key / authorization 是合法鉴权头名。错误不回显头名原文。
        anyhow::ensure!(
            name.len() <= MAX_EXTRA_FIELD_NAME_LEN,
            "自定义鉴权头名称过长"
        );
        anyhow::ensure!(
            !secret_value_in_name(name),
            "自定义鉴权头名称不得包含密钥，密钥请放在 API Key 栏"
        );
    }
    Ok(())
}

/// 保存与 WSL 同步入口共用同一套字段校验，避免未经校验的提供商配置落库。
pub(crate) fn validate_provider_fields(
    name: &str,
    base_url: &str,
    wire_api: &str,
    auth_header: Option<&str>,
    extra_headers: &serde_json::Map<String, serde_json::Value>,
    extra_query: &serde_json::Map<String, serde_json::Value>,
    extra_body: &serde_json::Value,
) -> anyhow::Result<(WireApi, String)> {
    let wire = WireApi::parse(wire_api).context("不支持的提供商协议")?;
    anyhow::ensure!(!name.trim().is_empty(), "提供商名称不能为空");
    let base_url = normalize_base_url(base_url, wire)?;
    validate_auth_header(auth_header)?;
    validate_extra_json(extra_headers, extra_query, extra_body)?;
    Ok((wire, base_url))
}

pub fn endpoint_url(base_url: &str, wire: WireApi) -> String {
    let base = base_url.trim_end_matches('/');
    match wire {
        WireApi::OpenAiChat => format!("{base}/chat/completions"),
        WireApi::OpenAiResponses => format!("{base}/responses"),
        WireApi::AnthropicMessages => {
            if base.ends_with("/v1") {
                format!("{base}/messages")
            } else {
                format!("{base}/v1/messages")
            }
        }
    }
}

pub fn models_url(base_url: &str, wire: WireApi) -> String {
    let base = endpoint_url(base_url, wire);
    let base = base
        .strip_suffix("/chat/completions")
        .or_else(|| base.strip_suffix("/responses"))
        .or_else(|| base.strip_suffix("/v1/messages"))
        .unwrap_or(&base);
    format!("{base}/models")
}

/// 疑似凭据字段名（HTTPS/回环下 extra 的第二道防线；远程明文 HTTP 已结构性
/// 拒绝全部 extra，不依赖本名单）。强特征子串直接命中；auth/key/pwd 等短词
/// 按分段判断，避免误杀 author、monkey 一类合法名称。
fn secret_key(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const NEEDLES: &[&str] = &[
        "token",
        "secret",
        "password",
        "passwd",
        "passphrase",
        "passcode",
        "totp",
        "credential",
        "cookie",
        "authorization",
        "authentication",
        "oauth",
        "apikey",
        "api-key",
        "api_key",
        "session",
        "private",
        "signature",
        "bearer",
        "certificate",
        "jwt",
    ];
    if NEEDLES.iter().any(|needle| lower.contains(needle)) {
        return true;
    }
    lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|segment| !segment.is_empty())
        .any(|segment| {
            matches!(
                segment,
                "key" | "auth" | "pwd" | "basic" | "cert" | "otp" | "sig" | "sso"
            ) || (segment.starts_with("key")
                && !matches!(segment, "keyboard" | "keynote" | "keystone"))
                || (segment.ends_with("key")
                    && !matches!(segment, "monkey" | "donkey" | "hockey" | "turkey"))
                || segment.ends_with("pwd")
                || (segment.starts_with("auth")
                    && !matches!(segment, "author" | "authors" | "authority"))
        })
}

/// 疑似凭据值形态：鉴权方案前缀、常见密钥前缀、JWT、Cookie/赋值串、
/// URL userinfo。裸随机串在 HTTPS 下无法可靠判定，不做熵嗅探以免误杀
/// 合法非密钥值（如 x-custom 的普通标识）。
fn secret_value(value: &str) -> bool {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    const PREFIXES: &[&str] = &[
        "bearer ",
        "bearer:",
        "basic ",
        "basic:",
        "token ",
        "token:",
        "apikey ",
        "api-key ",
        "digest ",
        "hmac ",
        "aws4-hmac-sha256",
        "sk-",
        "sk_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxr-",
        "xoxs-",
        "glpat-",
        "hf_",
        "aiza",
        "ya29.",
        "-----begin",
    ];
    if PREFIXES.iter().any(|prefix| lower.starts_with(prefix)) {
        return true;
    }
    // AWS Access Key ID：AKIA/ASIA + 16 位大写字母数字（避免误杀 "Asia/..."）。
    if trimmed.len() >= 20
        && (trimmed.starts_with("AKIA") || trimmed.starts_with("ASIA"))
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    {
        return true;
    }
    // JWT：eyJ 开头的三段 base64url。
    let segments: Vec<&str> = trimmed.split('.').collect();
    if segments.len() == 3
        && trimmed.len() >= 20
        && segments[0].starts_with("eyJ")
        && segments.iter().all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        })
    {
        return true;
    }
    // Cookie / 查询串式赋值：session=、access_token= 等藏在普通值里。
    const ASSIGNMENTS: &[&str] = &[
        "session=",
        "sessionid=",
        "session_id=",
        "connect.sid=",
        "phpsessid=",
        "jsessionid=",
        "auth=",
        "auth_token=",
        "access_token=",
        "api_key=",
        "apikey=",
        "token=",
        "secret=",
        "password=",
        "jwt=",
        "sid=",
        // 预签名 URL 参数：签名本身即凭据。
        "x-amz-signature=",
        "x-amz-credential=",
        "x-amz-security-token=",
        "x-goog-signature=",
        "x-goog-credential=",
    ];
    if ASSIGNMENTS.iter().any(|needle| lower.contains(needle)) {
        return true;
    }
    // URL userinfo：https://user:pass@host 形式的凭据。
    if let Some((_, rest)) = lower.split_once("://") {
        let authority = rest.split('/').next().unwrap_or_default();
        if authority.contains('@') {
            return true;
        }
    }
    false
}

pub fn validate_extra_json(
    extra_headers: &serde_json::Map<String, serde_json::Value>,
    extra_query: &serde_json::Map<String, serde_json::Value>,
    extra_body: &serde_json::Value,
) -> anyhow::Result<()> {
    const RESERVED_BODY_KEYS: &[&str] = &[
        "model",
        "messages",
        "input",
        "tools",
        "stream",
        "system",
        "tool_choice",
        "store",
        "include",
    ];
    let safe_value = |value: &str, label: &str| -> anyhow::Result<()> {
        anyhow::ensure!(
            !value.chars().any(|ch| ch.is_control()),
            "{label} 不能包含控制字符"
        );
        anyhow::ensure!(
            !secret_value(value),
            "{label} 不得包含密钥值，请放在 API Key 栏"
        );
        Ok(())
    };
    for (name, value) in extra_headers {
        anyhow::ensure!(
            !extra_field_name_is_secret(name),
            "密钥类请求头请通过鉴权头 + API Key 配置，不要把密钥写进请求头名称"
        );
        anyhow::ensure!(validate_header_token(name), "自定义请求头名称无效");
        let shown = display_extra_name(name);
        anyhow::ensure!(value.is_string(), "自定义请求头 {shown} 必须是字符串");
        safe_value(
            value.as_str().unwrap_or_default(),
            &format!("自定义请求头 {shown}"),
        )?;
    }
    for (name, value) in extra_query {
        anyhow::ensure!(
            !extra_field_name_is_secret(name),
            "密钥类参数请放在 API Key 栏，不要把密钥写进附加 Query 参数名称"
        );
        let shown = display_extra_name(name);
        anyhow::ensure!(
            !name.is_empty()
                && name.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                }),
            "附加 Query 参数名称 {shown} 无效"
        );
        anyhow::ensure!(value.is_string(), "附加 Query 参数 {shown} 必须是字符串");
        safe_value(
            value.as_str().unwrap_or_default(),
            &format!("附加 Query 参数 {shown}"),
        )?;
    }
    anyhow::ensure!(
        extra_body.is_null() || extra_body.is_object(),
        "附加请求体必须是 JSON 对象"
    );
    fn validate_body(value: &serde_json::Value, path: &str) -> anyhow::Result<()> {
        match value {
            serde_json::Value::Object(object) => {
                for (name, child) in object {
                    anyhow::ensure!(
                        !extra_field_name_is_secret(name),
                        "密钥类参数请放在 API Key 栏，不要把密钥写进附加请求体字段名"
                    );
                    validate_body(child, &format!("{path}{}.", display_extra_name(name)))?;
                }
            }
            serde_json::Value::Array(items) => {
                for (index, child) in items.iter().enumerate() {
                    validate_body(child, &format!("{path}[{index}]."))?;
                }
            }
            serde_json::Value::String(text) => {
                anyhow::ensure!(
                    !text.chars().any(|ch| ch.is_control()),
                    "附加请求体 {path} 不能包含控制字符"
                );
                anyhow::ensure!(
                    !secret_value(text),
                    "附加请求体 {path} 不得包含密钥值，请放在 API Key 栏"
                );
            }
            _ => {}
        }
        Ok(())
    }
    if let Some(object) = extra_body.as_object() {
        for (name, _) in object {
            anyhow::ensure!(
                !RESERVED_BODY_KEYS.contains(&name.as_str()),
                "附加请求体不得覆盖核心字段 {name}"
            );
        }
        validate_body(extra_body, "")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn normalizes_base_urls_without_double_v1_or_suffix() {
        assert_eq!(
            normalize_base_url("https://api.openai.com/v1/", WireApi::OpenAiChat).unwrap(),
            "https://api.openai.com/v1/"
        );
        assert_eq!(
            normalize_base_url("https://api.anthropic.com/", WireApi::AnthropicMessages).unwrap(),
            "https://api.anthropic.com/v1/"
        );
        assert_eq!(
            normalize_base_url(
                "https://example.com/v1/chat/completions",
                WireApi::OpenAiChat
            )
            .unwrap(),
            "https://example.com/v1/"
        );
        assert_eq!(
            endpoint_url("https://api.anthropic.com/v1/", WireApi::AnthropicMessages),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            models_url("https://api.openai.com/v1/", WireApi::OpenAiResponses),
            "https://api.openai.com/v1/models"
        );
    }

    #[test]
    fn rejects_secret_leakage_in_extra_fields() {
        let mut query = serde_json::Map::new();
        query.insert("api_key".into(), serde_json::json!("bad"));
        assert!(
            validate_extra_json(&serde_json::Map::new(), &query, &serde_json::json!({})).is_err()
        );
        assert!(validate_extra_json(
            &serde_json::Map::new(),
            &serde_json::Map::new(),
            &serde_json::json!({"messages": []})
        )
        .is_err());
        assert!(validate_extra_json(
            &serde_json::Map::new(),
            &serde_json::Map::new(),
            &serde_json::json!({"enable_thinking": false})
        )
        .is_ok());
        let mut headers = serde_json::Map::new();
        headers.insert("Authorization".into(), serde_json::json!("Bearer leaked"));
        assert!(
            validate_extra_json(&headers, &serde_json::Map::new(), &serde_json::Value::Null)
                .is_err()
        );
        let mut headers = serde_json::Map::new();
        headers.insert("X-Org".into(), serde_json::json!(1));
        assert!(
            validate_extra_json(&headers, &serde_json::Map::new(), &serde_json::Value::Null)
                .is_err()
        );
        assert!(validate_extra_json(
            &serde_json::Map::new(),
            &serde_json::Map::new(),
            &serde_json::json!("not-an-object")
        )
        .is_err());
    }

    #[test]
    fn rejects_malformed_base_urls_and_userinfo() {
        for raw in [
            "https://user:secret123@api.example.com/v1",
            "https://api.example.com/v1?api_key=leak",
            "https://api.example.com/v1#frag",
            "https://api.example.com/v1\r\nX-Injected: 1",
            "https://api.example.com/v1 /extra",
            "https://api.example.com:notaport/v1",
            "ftp://api.example.com/v1",
        ] {
            assert!(
                normalize_base_url(raw, WireApi::OpenAiChat).is_err(),
                "应拒绝非法地址：{raw:?}"
            );
        }
        assert_eq!(
            normalize_base_url("http://127.0.0.1:11434/v1/", WireApi::OpenAiChat).unwrap(),
            "http://127.0.0.1:11434/v1/"
        );
        let empty = serde_json::Map::new();
        assert!(validate_plain_http_credentials(
            "http://127.0.0.1:11434/v1/",
            true,
            &empty,
            &empty,
            &Value::Null
        )
        .is_ok());
        assert!(validate_plain_http_credentials(
            "https://api.example.com/v1/",
            true,
            &empty,
            &empty,
            &Value::Null
        )
        .is_ok());
        assert!(validate_plain_http_credentials(
            "http://192.168.1.8:11434/v1/",
            false,
            &empty,
            &empty,
            &Value::Null
        )
        .is_ok());
        assert!(validate_plain_http_credentials(
            "http://192.168.1.8:11434/v1/",
            true,
            &empty,
            &empty,
            &Value::Null
        )
        .is_err());
    }

    #[test]
    fn validates_auth_header_and_extra_values() {
        assert!(validate_auth_header(Some("x-api-key")).is_ok());
        assert!(validate_auth_header(Some("api-key")).is_ok());
        assert!(validate_auth_header(Some("authorization")).is_ok());
        assert!(validate_auth_header(Some("anthropic-beta")).is_ok());
        assert!(validate_auth_header(None).is_ok());
        for name in ["X-Bad: evil", "X-Bad\r\nInjected: 1", "X Bad"] {
            assert!(validate_auth_header(Some(name)).is_err(), "应拒绝 {name:?}");
        }
        // 头名栏不能填密钥本身（含加前缀段 / 无分隔拼接变体），超长也拒绝；
        // 错误信息不回显原文。
        for name in [
            "sk-live-abc123",
            "x-sk-live-abc123",
            "xsk-live-abc123",
            "ghp_0123456789abcdefghij",
            "my_ghp_0123456789abcdefghij",
        ] {
            let err = validate_auth_header(Some(name)).unwrap_err().to_string();
            assert!(!err.contains(name), "错误信息不应回显密钥：{err}");
        }
        let long_name = "a".repeat(MAX_EXTRA_FIELD_NAME_LEN + 1);
        assert!(validate_auth_header(Some(&long_name)).is_err());
        let mut headers = serde_json::Map::new();
        headers.insert("X-Org".into(), serde_json::json!("Bearer sk-leaked"));
        assert!(validate_extra_json(&headers, &Default::default(), &Value::Null).is_err());
        let mut headers = serde_json::Map::new();
        headers.insert("X-org\r\nEvil".into(), serde_json::json!("1"));
        assert!(validate_extra_json(&headers, &Default::default(), &Value::Null).is_err());
        let mut query = serde_json::Map::new();
        query.insert("version".into(), serde_json::json!("sk-leaked"));
        assert!(validate_extra_json(&Default::default(), &query, &Value::Null).is_err());
        assert!(validate_extra_json(
            &Default::default(),
            &Default::default(),
            &json!({"nested": {"api_key": "leak"}})
        )
        .is_err());
        assert!(validate_extra_json(
            &Default::default(),
            &Default::default(),
            &json!({"nested": [{"token": "leak"}]})
        )
        .is_err());
        assert!(validate_extra_json(
            &Default::default(),
            &Default::default(),
            &json!({"nested": {"enable_thinking": false}, "items": ["ok"]})
        )
        .is_ok());
    }

    fn map_of(pairs: &[(&str, &str)]) -> serde_json::Map<String, Value> {
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), json!(value)))
            .collect()
    }

    #[test]
    fn remote_plain_http_rejects_any_extra_headers_and_query() {
        let empty = serde_json::Map::new();
        // Cookie 头、任意自定义头（含裸值）、任意 Query 参数一律拒绝，
        // 不靠名称/值嗅探；api_key 留空也一样。
        for headers in [
            map_of(&[("Cookie", "session=abc123")]),
            map_of(&[("X-Custom", "bare-secret-value")]),
            map_of(&[("X-Title", "my-app")]),
        ] {
            assert!(
                validate_plain_http_credentials(
                    "http://192.168.1.8:11434/v1/",
                    false,
                    &headers,
                    &empty,
                    &Value::Null
                )
                .is_err(),
                "远程明文 HTTP 应拒绝附加请求头：{headers:?}"
            );
        }
        for query in [
            map_of(&[("api-version", "2024-10-21")]),
            map_of(&[("session", "abc123")]),
        ] {
            assert!(
                validate_plain_http_credentials(
                    "http://192.168.1.8:11434/v1/",
                    false,
                    &empty,
                    &query,
                    &Value::Null
                )
                .is_err(),
                "远程明文 HTTP 应拒绝附加 Query：{query:?}"
            );
        }
        // extra_body：字符串参数拒绝，数字/布尔参数保留。
        assert!(validate_plain_http_credentials(
            "http://192.168.1.8:11434/v1/",
            false,
            &empty,
            &empty,
            &json!({"reasoning_effort": "high"})
        )
        .is_err());
        assert!(validate_plain_http_credentials(
            "http://192.168.1.8:11434/v1/",
            false,
            &empty,
            &empty,
            &json!({"enable_thinking": false, "temperature": 0.7, "num_ctx": 8192})
        )
        .is_ok());
        // 回环 http 与 https 不受明文规则限制（疑似凭据由 validate_extra_json 管）。
        let headers = map_of(&[("X-Custom", "plain-value")]);
        let query = map_of(&[("api-version", "2024-10-21")]);
        for base in [
            "http://127.0.0.1:11434/v1/",
            "http://[::1]:11434/v1/",
            "https://api.example.com/v1/",
        ] {
            assert!(
                validate_plain_http_credentials(
                    base,
                    true,
                    &headers,
                    &query,
                    &json!({"reasoning_effort": "high"})
                )
                .is_ok(),
                "{base} 应允许 extra"
            );
        }
    }

    #[test]
    fn extra_json_rejects_credential_names_and_values_on_https() {
        let empty = serde_json::Map::new();
        for name in [
            "Cookie",
            "Set-Cookie",
            "X-Auth",
            "X-Credential",
            "X-Session-Id",
            "Passwd",
            "X-Pwd",
            "X-Private-Key",
            "Authorization",
            "X-Api-Key",
        ] {
            let headers = map_of(&[(name, "whatever")]);
            assert!(
                validate_extra_json(&headers, &empty, &Value::Null).is_err(),
                "应拒绝凭据类请求头 {name}"
            );
        }
        for value in [
            "Bearer abc",
            "Basic dXNlcjpwYXNz",
            "token abc",
            "sk-live-abc",
            "session=abc123; Path=/",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.signaturepart",
            "ghp_0123456789abcdefghij",
            "https://user:pass@example.com/hook",
        ] {
            let headers = map_of(&[("X-Custom", value)]);
            assert!(
                validate_extra_json(&headers, &empty, &Value::Null).is_err(),
                "应拒绝凭据形态值 {value:?}"
            );
        }
        for name in ["session_id", "auth", "passwd", "credential"] {
            let query = map_of(&[(name, "abc")]);
            assert!(
                validate_extra_json(&empty, &query, &Value::Null).is_err(),
                "应拒绝凭据类 Query {name}"
            );
        }
        for body in [
            json!({"cookie": "session=abc"}),
            json!({"nested": {"auth": "abc"}}),
            json!({"nested": {"passwd": "abc"}}),
            json!({"note": "Basic dXNlcjpwYXNz"}),
            json!({"items": ["sk-live-abc"]}),
        ] {
            assert!(
                validate_extra_json(&empty, &empty, &body).is_err(),
                "应拒绝凭据类请求体 {body}"
            );
        }
        // 合法非密钥 extra 在 https/回环下仍可用。
        let headers = map_of(&[
            ("anthropic-beta", "output-128k-2025-02-19"),
            ("x-title", "my-app"),
            ("http-referer", "https://example.com/app"),
            ("user-agent", "vela/1.0"),
            ("accept", "application/json"),
            ("content-type", "application/json"),
            ("x-custom", "plain-value"),
            ("x-author", "team-a"),
        ]);
        let query = map_of(&[("api-version", "2024-10-21")]);
        assert!(validate_extra_json(
            &headers,
            &query,
            &json!({"enable_thinking": false, "reasoning_effort": "high"})
        )
        .is_ok());
    }

    #[test]
    fn extra_field_names_must_not_carry_recognizable_secrets() {
        let empty = serde_json::Map::new();
        // 字段名本身是可识别密钥（值只是布尔/数字）：远程明文与 HTTPS
        // 两条路径都拒绝，嵌套对象键名同样查。
        for body in [
            json!({"sk-live-abc123": false}),
            json!({"a": {"ghp_0123456789abcdefghij": 1}}),
            json!({"items": [{"sk-live-abc123": false}]}),
        ] {
            assert!(
                validate_plain_http_credentials(
                    "http://192.168.1.8:11434/v1/",
                    false,
                    &empty,
                    &empty,
                    &body
                )
                .is_err(),
                "远程明文应拒绝密钥形态字段名 {body}"
            );
            assert!(
                validate_extra_json(&empty, &empty, &body).is_err(),
                "HTTPS 路径应拒绝密钥形态字段名 {body}"
            );
        }
        // extra_headers / extra_query 键名同类残留一并覆盖。
        let headers = map_of(&[("sk-live-abc123", "plain")]);
        assert!(validate_extra_json(&headers, &empty, &Value::Null).is_err());
        let query = map_of(&[("ghp_0123456789abcdefghij", "plain")]);
        assert!(validate_extra_json(&empty, &query, &Value::Null).is_err());
        // 加一个前缀段藏进字段名（分隔符后后缀判定，任意分隔位置）：
        // 远程明文 body、HTTPS 头/Query/嵌套键名三路都拒绝。
        for body in [
            json!({"x-sk-live-abc123": false}),
            json!({"a": {"my_ghp_0123456789abcdefghij": 1}}),
            json!({"a.github_pat_0123456789abcdefghij": false}),
            json!({"a-b_c.d-sk-live-abc123": false}),
            // 无分隔符拼接的长特征前缀同样拒绝。
            json!({"xsk-live-abc123": false}),
            json!({"xghp_0123456789abcdefghij": false}),
            json!({"xgithub_pat_0123456789abcdefghij": false}),
        ] {
            assert!(
                validate_plain_http_credentials(
                    "http://192.168.1.8:11434/v1/",
                    false,
                    &empty,
                    &empty,
                    &body
                )
                .is_err(),
                "远程明文应拒绝加前缀段的密钥字段名 {body}"
            );
            assert!(
                validate_extra_json(&empty, &empty, &body).is_err(),
                "HTTPS 路径应拒绝加前缀段的密钥字段名 {body}"
            );
        }
        let headers = map_of(&[("x-sk-live-abc123", "plain")]);
        assert!(validate_extra_json(&headers, &empty, &Value::Null).is_err());
        for name in [
            "x-ghp_0123456789abcdefghij",
            "my_ghp_0123456789abcdefghij",
            "a.github_pat_0123456789abcdefghij",
        ] {
            let query = map_of(&[(name, "plain")]);
            assert!(
                validate_extra_json(&empty, &query, &Value::Null).is_err(),
                "应拒绝加前缀段的密钥 Query 名 {name}"
            );
        }
        // 超长字段名拒绝（合法参数名远短于上限）。
        let long_name = "a".repeat(MAX_EXTRA_FIELD_NAME_LEN + 1);
        let mut body = serde_json::Map::new();
        body.insert(long_name, json!(false));
        assert!(validate_extra_json(&empty, &empty, &Value::Object(body)).is_err());
        // 合法字段名不误杀：远程明文非字符串参数与 HTTPS 均放行。
        // task-force / disk-io / task_force / chf_rate 含短密钥前缀子串，
        // 不得被裸 contains 误杀；anthropic-beta 是合法非密钥头。
        let body = json!({
            "enable_thinking": false,
            "temperature": 0.7,
            "num_ctx": 8192,
            "task-force": false,
            "disk-io": 1,
            "task_force": true,
            "chf_rate": 1
        });
        assert!(validate_plain_http_credentials(
            "http://192.168.1.8:11434/v1/",
            false,
            &empty,
            &empty,
            &body
        )
        .is_ok());
        assert!(validate_extra_json(&empty, &empty, &body).is_ok());
        let headers = map_of(&[("anthropic-beta", "output-128k-2025-02-19")]);
        assert!(validate_extra_json(&headers, &empty, &Value::Null).is_ok());
        // 错误信息不回显疑似密钥字段名（含加前缀段变体），
        // 避免经 test_provider 写入 DB。
        for body in [
            json!({"sk-live-abc123": false}),
            json!({"x-sk-live-abc123": false}),
            json!({"nested": {"x-sk-live-abc123": false}}),
        ] {
            let err = validate_extra_json(&empty, &empty, &body)
                .unwrap_err()
                .to_string();
            assert!(
                !err.contains("sk-live-abc123"),
                "错误信息不应回显密钥：{err}"
            );
        }
        let headers = map_of(&[("x-sk-live-abc123", "plain")]);
        let err = validate_extra_json(&headers, &empty, &Value::Null)
            .unwrap_err()
            .to_string();
        assert!(
            !err.contains("sk-live-abc123"),
            "错误信息不应回显密钥：{err}"
        );
    }

    #[test]
    fn credential_detection_covers_passphrase_and_colon_schemes() {
        let empty = serde_json::Map::new();
        for name in ["X-Passphrase", "X-Passcode", "X-Totp"] {
            let headers = map_of(&[(name, "whatever")]);
            assert!(
                validate_extra_json(&headers, &empty, &Value::Null).is_err(),
                "应拒绝凭据类请求头 {name}"
            );
        }
        for value in [
            "Bearer: abc123",
            "https://example.com/hook?X-Amz-Signature=deadbeef&X-Amz-Expires=60",
        ] {
            let headers = map_of(&[("X-Custom", value)]);
            assert!(
                validate_extra_json(&headers, &empty, &Value::Null).is_err(),
                "应拒绝凭据形态值 {value:?}"
            );
        }
    }

    #[test]
    fn loopback_detection_rejects_invalid_127_and_userinfo_tricks() {
        assert!(is_remote_plain_http("http://127.999.999.999:11434/v1/"));
        assert!(is_remote_plain_http(
            "http://127.0.0.1.evil.example:11434/v1/"
        ));
        assert!(is_remote_plain_http(
            "http://127.0.0.1@evil.example:11434/v1/"
        ));
        assert!(!is_remote_plain_http("http://127.0.0.1:11434/v1/"));
        assert!(!is_remote_plain_http("http://127.1.2.3:11434/v1/"));
        assert!(!is_remote_plain_http("http://[::1]:11434/v1/"));
    }

    #[test]
    fn send_guard_blocks_legacy_remote_http_extra() {
        let provider = |base_url: &str, headers: serde_json::Map<String, Value>| Provider {
            id: "legacy".into(),
            name: "Legacy".into(),
            base_url: base_url.into(),
            wire_api: "openai_chat".into(),
            preset: None,
            api_key_configured: false,
            auth_header: None,
            extra_headers: headers,
            extra_query: Default::default(),
            extra_body: Value::Null,
            send_reasoning: false,
            models: vec![],
            status: "untested".into(),
            reason: String::new(),
        };
        // 存量远程 http + Cookie / 任意 extra：无 api_key 也不能发送。
        assert!(validate_provider_for_send(
            &provider(
                "http://192.168.1.8:11434/v1/",
                map_of(&[("Cookie", "session=abc")])
            ),
            None
        )
        .is_err());
        assert!(validate_provider_for_send(
            &provider(
                "http://192.168.1.8:11434/v1/",
                map_of(&[("X-Custom", "plain")])
            ),
            None
        )
        .is_err());
        // 存量 https + Cookie 同样拦截；https + 非密钥 extra 放行。
        assert!(validate_provider_for_send(
            &provider(
                "https://api.example.com/v1/",
                map_of(&[("Cookie", "session=abc")])
            ),
            Some("key")
        )
        .is_err());
        assert!(validate_provider_for_send(
            &provider(
                "https://api.example.com/v1/",
                map_of(&[("x-title", "my-app")])
            ),
            Some("key")
        )
        .is_ok());
        // 回环 http + 非密钥 extra + key 放行。
        assert!(validate_provider_for_send(
            &provider(
                "http://127.0.0.1:11434/v1/",
                map_of(&[("X-Custom", "plain")])
            ),
            Some("key")
        )
        .is_ok());
    }
}
