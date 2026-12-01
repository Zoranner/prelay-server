//! 客户端计算机域的连接准入策略。
//!
//! 域由桌面客户端在注册时上报，服务端只按部署配置的完整域名列表做精确匹配。
//! 这是连接准入护栏，不是密码学身份验证，也不能替代网络访问控制。

const ALLOWLIST_ENV: &str = "CLIENT_DOMAIN_ALLOWLIST";

/// 允许连接的客户端计算机域。
///
/// 未配置时放行所有客户端；配置后只放行上报域名与列表完全一致的客户端。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientDomainPolicy {
    allowed: Option<Vec<String>>,
}

impl ClientDomainPolicy {
    /// 启动时读取 `CLIENT_DOMAIN_ALLOWLIST`；逗号分隔，未设置或为空表示不限制。
    pub fn from_environment() -> Self {
        Self::from_allowlist(std::env::var(ALLOWLIST_ENV).ok().as_deref())
    }

    pub fn from_allowlist(value: Option<&str>) -> Self {
        let Some(value) = value else {
            return Self::default();
        };
        let allowed: Vec<String> = value
            .split(',')
            .map(normalize)
            .filter(|domain| !domain.is_empty())
            .collect();
        if allowed.is_empty() {
            return Self::default();
        }
        Self {
            allowed: Some(allowed),
        }
    }

    /// 未配置限制时放行一切；配置后必须上报且与列表中的完整域名一致。
    pub fn allows(&self, reported: Option<&str>) -> bool {
        let Some(allowed) = &self.allowed else {
            return true;
        };
        let Some(reported) = reported.map(normalize).filter(|domain| !domain.is_empty()) else {
            return false;
        };
        allowed.iter().any(|domain| domain == &reported)
    }
}

fn normalize(value: &str) -> String {
    value.trim().trim_end_matches('.').to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::ClientDomainPolicy;

    #[test]
    fn unrestricted_policy_accepts_every_client() {
        let policy = ClientDomainPolicy::from_allowlist(None);

        assert!(policy.allows(None));
        assert!(policy.allows(Some("corp.example.com")));
        assert!(policy.allows(Some("other.example.com")));
    }

    #[test]
    fn blank_allowlist_stays_unrestricted() {
        assert!(ClientDomainPolicy::from_allowlist(Some(" , ,")).allows(None));
    }

    #[test]
    fn accepts_listed_domains_case_insensitively() {
        let policy =
            ClientDomainPolicy::from_allowlist(Some(" Corp.Example.COM , branch.example.com "));

        assert!(policy.allows(Some("corp.example.com")));
        assert!(policy.allows(Some("CORP.EXAMPLE.COM.")));
        assert!(policy.allows(Some("branch.example.com")));
    }

    #[test]
    fn rejects_domains_outside_the_list() {
        let policy = ClientDomainPolicy::from_allowlist(Some("corp.example.com"));

        assert!(!policy.allows(Some("other.example.com")));
        assert!(!policy.allows(Some("sub.corp.example.com")));
        assert!(!policy.allows(Some("example.com")));
    }

    #[test]
    fn matches_the_full_dns_namespace_without_netbios_or_subdomain_fallback() {
        let policy = ClientDomainPolicy::from_allowlist(Some("rd.kim"));

        assert!(policy.allows(Some("rd.kim")));
        assert!(!policy.allows(Some("RD")));
        assert!(!policy.allows(Some("sub.rd.kim")));
    }

    #[test]
    fn rejects_missing_domain_when_restricted() {
        let policy = ClientDomainPolicy::from_allowlist(Some("corp.example.com"));

        assert!(!policy.allows(None));
        assert!(!policy.allows(Some("   ")));
    }
}
