use std::collections::{BTreeMap, HashSet};

use axum::http::header::{HeaderName, HeaderValue, AUTHORIZATION, PROXY_AUTHORIZATION};

use super::{
    CatalogQuota, CatalogRequestHeader, CatalogRequestHeaderValue, ProviderCatalogError,
    ProviderProtocol, ProviderRating, QuotaAdapterKind, QuotaAuth, RawImageGenerationModel,
    RawLanguageModel, RawProvider, RawProviderQuota, RawRequestHeaderValue, INPUT_MODALITIES,
    OUTPUT_MODALITIES, REASONING_EFFORTS,
};

pub(super) fn validate_language_model(
    model_id: &str,
    model: &RawLanguageModel,
) -> Result<(), ProviderCatalogError> {
    validate_context_window(model_id, model.context_window, model.max_context_window)?;
    if model
        .effective_context_window_percent
        .is_some_and(|percent| percent == 0 || percent > 100)
    {
        return Err(ProviderCatalogError(format!(
            "语言模型 {model_id} 的有效上下文比例无效"
        )));
    }
    if model
        .truncation_policy
        .as_ref()
        .is_some_and(|policy| policy.mode.trim().is_empty() || policy.limit == 0)
    {
        return Err(ProviderCatalogError(format!(
            "语言模型 {model_id} 的截断策略无效"
        )));
    }
    validate_modalities(
        model_id,
        "输入",
        model.input_modalities.as_deref(),
        &INPUT_MODALITIES,
    )?;
    validate_reasoning(
        model_id,
        model.reasoning_efforts.as_deref(),
        model.default_reasoning_effort.as_deref(),
    )
}

pub(super) fn validate_image_generation_model(
    model_id: &str,
    model: &RawImageGenerationModel,
) -> Result<(), ProviderCatalogError> {
    validate_modalities(
        model_id,
        "输入",
        model.input_modalities.as_deref(),
        &INPUT_MODALITIES,
    )?;
    validate_modalities(
        model_id,
        "输出",
        model.output_modalities.as_deref(),
        &OUTPUT_MODALITIES,
    )?;
    for (label, values) in [
        ("尺寸", model.sizes.as_deref()),
        ("质量", model.quality_options.as_deref()),
        ("背景", model.background_options.as_deref()),
        ("输出格式", model.output_formats.as_deref()),
    ] {
        validate_nonempty_values(model_id, label, values)?;
    }
    Ok(())
}

fn validate_context_window(
    model_id: &str,
    context_window: Option<u64>,
    max_context_window: Option<u64>,
) -> Result<(), ProviderCatalogError> {
    if context_window == Some(0) {
        return Err(ProviderCatalogError(format!(
            "语言模型 {model_id} 的上下文窗口必须大于零"
        )));
    }
    if max_context_window == Some(0)
        || max_context_window
            .is_some_and(|maximum| context_window.is_some_and(|current| maximum < current))
    {
        return Err(ProviderCatalogError(format!(
            "语言模型 {model_id} 的最大上下文窗口无效"
        )));
    }
    Ok(())
}

fn validate_modalities(
    model_id: &str,
    label: &str,
    modalities: Option<&[String]>,
    allowed: &[&str],
) -> Result<(), ProviderCatalogError> {
    let Some(modalities) = modalities else {
        return Ok(());
    };
    let unique = modalities
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    if unique.len() != modalities.len()
        || modalities
            .iter()
            .any(|value| !allowed.contains(&value.as_str()))
    {
        return Err(ProviderCatalogError(format!(
            "模型 {model_id} 的{label}模态无效"
        )));
    }
    Ok(())
}

fn validate_nonempty_values(
    model_id: &str,
    label: &str,
    values: Option<&[String]>,
) -> Result<(), ProviderCatalogError> {
    let Some(values) = values else {
        return Ok(());
    };
    let unique = values.iter().map(String::as_str).collect::<HashSet<_>>();
    if values.iter().any(|value| value.trim().is_empty()) || unique.len() != values.len() {
        return Err(ProviderCatalogError(format!(
            "图像生成模型 {model_id} 的{label}配置无效"
        )));
    }
    Ok(())
}

fn validate_reasoning(
    model_id: &str,
    efforts: Option<&[String]>,
    default_effort: Option<&str>,
) -> Result<(), ProviderCatalogError> {
    if let Some(efforts) = efforts {
        let unique = efforts.iter().map(String::as_str).collect::<HashSet<_>>();
        if unique.len() != efforts.len()
            || efforts
                .iter()
                .any(|effort| !REASONING_EFFORTS.contains(&effort.as_str()))
        {
            return Err(ProviderCatalogError(format!(
                "语言模型 {model_id} 的思考档位无效"
            )));
        }
    }
    if let Some(default_effort) = default_effort {
        if !REASONING_EFFORTS.contains(&default_effort)
            || !efforts.is_some_and(|efforts| efforts.contains(&default_effort.to_string()))
        {
            return Err(ProviderCatalogError(format!(
                "语言模型 {model_id} 的默认思考档位无效"
            )));
        }
    } else if efforts.is_some_and(|efforts| !efforts.is_empty()) {
        return Err(ProviderCatalogError(format!(
            "语言模型 {model_id} 配置思考档位时必须指定默认值"
        )));
    }
    Ok(())
}

pub(super) fn validate_protocols(
    provider_id: &str,
    protocols: &[ProviderProtocol],
) -> Result<(), ProviderCatalogError> {
    if protocols.is_empty() {
        return Err(ProviderCatalogError(format!(
            "供应商 {provider_id} 未配置协议"
        )));
    }
    let mut previous_position = None;
    for protocol in protocols {
        let position = ProviderProtocol::ORDERED
            .iter()
            .position(|candidate| candidate == protocol)
            .expect("all protocol enum variants are ordered");
        if previous_position.is_some_and(|previous| position <= previous) {
            return Err(ProviderCatalogError(format!(
                "供应商 {provider_id} 的 protocols 未按固定顺序排列"
            )));
        }
        previous_position = Some(position);
    }
    Ok(())
}

pub(super) fn validate_protocol_base_urls(
    provider_id: &str,
    provider: &RawProvider,
    base_url: &str,
) -> Result<Vec<(ProviderProtocol, String)>, ProviderCatalogError> {
    let mut urls = Vec::new();
    for protocol in ProviderProtocol::ORDERED {
        let key = protocol_key(protocol);
        if let Some(url) = provider.protocol_base_urls.get(key) {
            if !provider.protocols.contains(&protocol) {
                return Err(ProviderCatalogError(format!(
                    "供应商 {provider_id} 为未声明协议 {key} 配置了 URL"
                )));
            }
            urls.push((protocol, required_value("协议 URL", url)?));
        }
    }
    if provider.protocol_base_urls.len() != urls.len() {
        return Err(ProviderCatalogError(format!(
            "供应商 {provider_id} 配置了未知协议 URL"
        )));
    }
    if base_url.is_empty() {
        return Err(ProviderCatalogError(format!(
            "供应商 {provider_id} 的默认 URL 不能为空"
        )));
    }
    Ok(urls)
}

pub(super) fn validate_provider_model_references<T>(
    provider_id: &str,
    category: &str,
    model_ids: &[String],
    models: &BTreeMap<String, T>,
) -> Result<(), ProviderCatalogError> {
    let mut unique_models = HashSet::new();
    for model_id in model_ids {
        if !unique_models.insert(model_id.as_str()) {
            return Err(ProviderCatalogError(format!(
                "供应商 {provider_id} 重复引用{category} {model_id}"
            )));
        }
        if !models.contains_key(model_id) {
            return Err(ProviderCatalogError(format!(
                "供应商 {provider_id} 引用了未知{category} {model_id}"
            )));
        }
    }
    Ok(())
}

pub(super) fn validate_provider_rating(
    provider_id: &str,
    rating: Option<&str>,
) -> Result<Option<ProviderRating>, ProviderCatalogError> {
    let Some(raw) = rating else {
        return Ok(None);
    };
    let value = raw.trim();
    if value.is_empty() {
        return Err(ProviderCatalogError(format!(
            "供应商 {provider_id} 的评级不能为空"
        )));
    }
    let rating = match value {
        "AAA" => ProviderRating::Aaa,
        "AA" => ProviderRating::Aa,
        "A" => ProviderRating::A,
        "B" => ProviderRating::B,
        "C" => ProviderRating::C,
        _ => {
            return Err(ProviderCatalogError(format!(
                "供应商 {provider_id} 的评级无效: {value}，可选 AAA、AA、A、B、C"
            )));
        }
    };
    Ok(Some(rating))
}

pub(super) fn validate_request_headers(
    provider_id: &str,
    provider: &RawProvider,
) -> Result<Vec<CatalogRequestHeader>, ProviderCatalogError> {
    let mut headers = Vec::with_capacity(provider.request_headers.len());
    let mut names = HashSet::new();
    for (raw_name, raw_value) in &provider.request_headers {
        let name = HeaderName::from_bytes(raw_name.trim().as_bytes()).map_err(|_| {
            ProviderCatalogError(format!("供应商 {provider_id} 的请求头名称无效: {raw_name}"))
        })?;
        if name == AUTHORIZATION || name == PROXY_AUTHORIZATION {
            return Err(ProviderCatalogError(format!(
                "供应商 {provider_id} 的认证头 {name} 必须由 auth_scheme 管理"
            )));
        }
        if !names.insert(name.clone()) {
            return Err(ProviderCatalogError(format!(
                "供应商 {provider_id} 重复声明请求头 {name}"
            )));
        }
        let value = match raw_value {
            RawRequestHeaderValue::Literal(value) => {
                let value = required_value("请求头值", value)?;
                HeaderValue::from_bytes(value.as_bytes()).map_err(|_| {
                    ProviderCatalogError(format!("供应商 {provider_id} 的请求头 {name} 值无效"))
                })?;
                CatalogRequestHeaderValue::Literal(value)
            }
            RawRequestHeaderValue::Source(source) => match source.source.trim() {
                "session_id" => CatalogRequestHeaderValue::SessionId,
                other => {
                    return Err(ProviderCatalogError(format!(
                        "供应商 {provider_id} 的请求头 {name} 来源无效: {other}"
                    )));
                }
            },
        };
        headers.push(CatalogRequestHeader { name, value });
    }
    Ok(headers)
}

pub(super) fn validate_upstream_model_names(
    provider_id: &str,
    provider: &RawProvider,
) -> Result<BTreeMap<String, String>, ProviderCatalogError> {
    let mut names = BTreeMap::new();
    for (model_id, upstream_model) in &provider.upstream_model_names {
        if !provider.language_models.contains(model_id)
            && !provider.image_generation_models.contains(model_id)
        {
            return Err(ProviderCatalogError(format!(
                "供应商 {provider_id} 为未引用的模型 {model_id} 配置了上游名称"
            )));
        }
        let upstream_model = required_value("上游模型名称", upstream_model)?;
        names.insert(model_id.clone(), upstream_model);
    }
    Ok(names)
}

fn required_value(label: &str, value: &str) -> Result<String, ProviderCatalogError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(ProviderCatalogError(format!("{label}不能为空")));
    }
    Ok(value.to_string())
}

/// 供应商条目的上游代理只接受 http/https；留空表示直连。
pub(super) fn validate_proxy_url(
    provider_id: &str,
    value: Option<&str>,
) -> Result<Option<String>, ProviderCatalogError> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let parsed = reqwest::Url::parse(value).map_err(|_| {
        ProviderCatalogError(format!("供应商 {provider_id} 的代理地址不是合法 URL"))
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ProviderCatalogError(format!(
            "供应商 {provider_id} 的代理地址只支持 http 或 https，收到 {}",
            parsed.scheme()
        )));
    }
    Ok(Some(value.to_string()))
}

pub(super) fn validate_provider_quota(
    provider_id: &str,
    quota: Option<&RawProviderQuota>,
) -> Result<Option<CatalogQuota>, ProviderCatalogError> {
    let Some(quota) = quota else {
        return Ok(None);
    };
    let adapter_name = quota.adapter.trim();
    let adapter = QuotaAdapterKind::parse(adapter_name).ok_or_else(|| {
        ProviderCatalogError(format!(
            "供应商 {provider_id} 的额度适配器 {adapter_name} 未知"
        ))
    })?;
    let url = quota.url.trim();
    if url.is_empty() {
        return Err(ProviderCatalogError(format!(
            "供应商 {provider_id} 的额度地址不能为空"
        )));
    }
    if !url.starts_with("https://") && !url.starts_with("http://") && !url.starts_with('/') {
        return Err(ProviderCatalogError(format!(
            "供应商 {provider_id} 的额度地址必须是绝对地址或以 / 开头"
        )));
    }
    let auth = match quota.auth.trim() {
        "bearer" => QuotaAuth::Bearer,
        "raw" => QuotaAuth::Raw,
        other => {
            return Err(ProviderCatalogError(format!(
                "供应商 {provider_id} 的额度鉴权方式 {other} 不支持"
            )))
        }
    };
    let timeout_secs = quota.timeout_secs.unwrap_or(8);
    if timeout_secs == 0 || timeout_secs > 30 {
        return Err(ProviderCatalogError(format!(
            "供应商 {provider_id} 的额度超时必须在 1 到 30 秒之间"
        )));
    }
    Ok(Some(CatalogQuota {
        adapter,
        url: url.to_string(),
        auth,
        timeout_secs,
    }))
}

fn protocol_key(protocol: ProviderProtocol) -> &'static str {
    match protocol {
        ProviderProtocol::ChatCompletions => "chat_completions",
        ProviderProtocol::Responses => "responses",
        ProviderProtocol::ImagesGenerations => "images_generations",
    }
}

#[cfg(test)]
mod tests {
    use super::validate_proxy_url;

    #[test]
    fn accepts_http_and_https_proxies_and_empty_values() {
        assert_eq!(
            validate_proxy_url("provider-a", Some(" http://127.0.0.1:7890 ")).expect("http proxy"),
            Some("http://127.0.0.1:7890".to_string())
        );
        assert_eq!(
            validate_proxy_url("provider-a", Some("https://proxy.internal:3128"))
                .expect("https proxy"),
            Some("https://proxy.internal:3128".to_string())
        );
        assert_eq!(
            validate_proxy_url("provider-a", Some("   ")).expect("blank proxy"),
            None
        );
        assert_eq!(
            validate_proxy_url("provider-a", None).expect("missing proxy"),
            None
        );
    }

    #[test]
    fn rejects_other_proxy_schemes_and_invalid_urls() {
        let error = validate_proxy_url("provider-a", Some("socks5://127.0.0.1:1080"))
            .expect_err("socks5 must be rejected");
        assert!(error.to_string().contains("http"), "{error}");

        let error = validate_proxy_url("provider-a", Some("127.0.0.1:7890"))
            .expect_err("invalid URL must be rejected");
        assert!(error.to_string().contains("不是合法 URL"), "{error}");
    }

    #[test]
    fn invalid_url_errors_do_not_echo_credentials() {
        let error = validate_proxy_url("provider-a", Some("http://user:secret@["))
            .expect_err("invalid URL must be rejected");

        assert!(!error.to_string().contains("secret"));
        assert!(!error.to_string().contains("user"));
    }
}
