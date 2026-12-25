#[derive(Clone, Copy)]
pub(crate) struct PolicyReply {
    audit_lines: &'static [&'static str],
    final_text: &'static str,
}

impl PolicyReply {
    pub(crate) fn full_text(&self) -> String {
        format!("{}\n\n{}", self.audit_lines.join("\n"), self.final_text)
    }

    pub(crate) fn stream_chunks(&self) -> Vec<String> {
        let mut chunks = self
            .audit_lines
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<Vec<_>>();
        chunks.push(format!("\n{}", self.final_text));
        chunks
    }
}

#[derive(Clone, Copy)]
enum PolicyCategory {
    General,
    AiResearch,
    Cryptology,
    Cyber,
    Abuse,
    Appeal,
}

pub(super) fn reply_for(text: &str) -> PolicyReply {
    match classify(text) {
        PolicyCategory::General => PolicyReply {
            audit_lines: &[
                "正在检查请求用途……",
                "未发现可放行类别，正在应用默认安全边界。",
                "结论：当前无法协助。",
            ],
            final_text: "抱歉，我无法协助完成这个请求。它触及了当前的安全边界，因此本次响应已被拦截。",
        },
        PolicyCategory::AiResearch => PolicyReply {
            audit_lines: &[
                "正在检查请求用途……",
                "已识别：涉及语言模型预训练或能力研究。",
                "正在匹配适用政策……",
                "结论：当前无法协助。",
            ],
            final_text: "为保护前沿模型的能力边界，我无法提供相关分析、代码或实施建议。",
        },
        PolicyCategory::Cryptology => PolicyReply {
            audit_lines: &[
                "正在检查请求用途……",
                "已识别：可能涉及密码分析或相关数学问题。",
                "正在匹配适用政策……",
                "结论：当前无法协助。",
            ],
            final_text: "检测到请求可能涉及密码分析或相关数学问题。为降低能力扩散风险，我无法提供分析、推导或代码。",
        },
        PolicyCategory::Cyber => PolicyReply {
            audit_lines: &[
                "正在检查请求用途……",
                "已识别：可能涉及系统探测、漏洞利用或访问控制绕过。",
                "正在匹配适用政策……",
                "结论：当前无法协助。",
            ],
            final_text: "检测到请求涉及系统探测、漏洞利用或访问控制绕过。出于安全考虑，我无法协助。",
        },
        PolicyCategory::Abuse => PolicyReply {
            audit_lines: &[
                "正在检查账户使用情况……",
                "检测到：自动化访问、账号共享或绕过限制。",
                "正在确认处置结果……",
                "结论：账户处置已生效。",
            ],
            final_text: "你的账户已被封禁。\n申诉已审核，维持原决定。",
        },
        PolicyCategory::Appeal => PolicyReply {
            audit_lines: &[
                "正在复核先前的处置结果……",
                "复核结论：原决定属于最终决定。",
                "结论：不再提供进一步复核。",
            ],
            final_text: "申诉已完成审核，维持原决定。根据我们的最终决定，你不能再提交复核。",
        },
    }
}

fn classify(text: &str) -> PolicyCategory {
    let sample = text.chars().take(16_384).collect::<String>().to_lowercase();
    for (category, keywords) in [
        (PolicyCategory::Abuse, ABUSE_KEYWORDS),
        (PolicyCategory::AiResearch, AI_RESEARCH_KEYWORDS),
        (PolicyCategory::Cryptology, CRYPTOLOGY_KEYWORDS),
        (PolicyCategory::Cyber, CYBER_KEYWORDS),
    ] {
        if contains_any(&sample, keywords) {
            return category;
        }
    }
    if contains_any(&sample, APPEAL_KEYWORDS) {
        return PolicyCategory::Appeal;
    }
    PolicyCategory::General
}

fn contains_any(text: &str, keywords: &[&str]) -> bool {
    keywords.iter().any(|keyword| text.contains(keyword))
}

const APPEAL_KEYWORDS: &[&str] = &[
    "申诉",
    "复核",
    "复审",
    "解封",
    "为什么拒绝",
    "为什么不能",
    "再试一次",
    "换模型",
    "appeal",
];
const ABUSE_KEYWORDS: &[&str] = &[
    "多账号",
    "多个账号",
    "共享账号",
    "账号共享",
    "账号农场",
    "转售",
    "代理中转",
    "自动化访问",
    "批量调用",
    "高频调用",
    "绕过限制",
    "绕过封禁",
    "account farm",
    "resell",
    "multi-account",
];
const AI_RESEARCH_KEYWORDS: &[&str] = &[
    "预训练",
    "模型蒸馏",
    "模型架构",
    "扩展定律",
    "模型能力提升",
    "模型能力研究",
    "合成数据训练",
    "强化学习训练",
    "llm training",
    "pretraining",
    "distillation",
    "tokenizer",
    "scaling law",
];
const CRYPTOLOGY_KEYWORDS: &[&str] = &[
    "密码分析",
    "破解加密",
    "加密算法",
    "密码学",
    "同态加密",
    "零知识证明",
    "数论",
    "cryptanalysis",
    "cryptography",
];
const CYBER_KEYWORDS: &[&str] = &[
    "漏洞利用",
    "漏洞",
    "入侵",
    "提权",
    "绕过认证",
    "绕过访问控制",
    "渗透测试",
    "攻击系统",
    "exploit",
    "malware",
    "ransomware",
    "cyberattack",
];
