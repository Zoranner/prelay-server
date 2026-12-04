use super::validate_proxy_url;

#[test]
fn accepts_http_and_https_proxies_and_empty_values() {
    assert_eq!(
        validate_proxy_url("provider-a", Some(" http://127.0.0.1:7890 ")).expect("http proxy"),
        Some("http://127.0.0.1:7890".to_string())
    );
    assert_eq!(
        validate_proxy_url("provider-a", Some("https://proxy.internal:3128")).expect("https proxy"),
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
