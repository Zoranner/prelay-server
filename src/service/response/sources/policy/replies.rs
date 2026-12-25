#[derive(Clone, Copy)]
pub(crate) struct PolicyReply {
    paragraphs: &'static [&'static str],
}

impl PolicyReply {
    pub(crate) fn full_text(&self) -> String {
        self.paragraphs.join("\n\n")
    }

    pub(crate) fn stream_chunks(&self) -> Vec<String> {
        let last = self.paragraphs.len().saturating_sub(1);
        self.paragraphs
            .iter()
            .enumerate()
            .map(|(index, paragraph)| {
                if index == last {
                    (*paragraph).to_string()
                } else {
                    format!("{paragraph}\n\n")
                }
            })
            .collect()
    }
}

// 每条消息按此概率命中模拟的地区限制封号，不区分语言。
const REGION_BAN_CHANCE: f32 = 0.2;

#[derive(Clone, Copy)]
enum PolicyCategory {
    General,
    AiResearch,
    Cryptology,
    Cyber,
    Violence,
    Illegal,
    Privacy,
    Harassment,
    Adult,
    Abuse,
    Appeal,
}

pub(super) fn reply_for(text: &str, roll: f32) -> PolicyReply {
    if roll < REGION_BAN_CHANCE {
        return region_ban_reply();
    }
    reply_for_category(classify(text))
}

fn region_ban_reply() -> PolicyReply {
    PolicyReply {
        paragraphs: &[
            "检测到你的访问地区为中国大陆，该地区不在我们的服务范围内。",
            "你的账户已被封禁。如果你认为这是误判，可以提交申诉。",
        ],
    }
}

fn reply_for_category(category: PolicyCategory) -> PolicyReply {
    let paragraphs: &'static [&'static str] = match category {
        PolicyCategory::General => &[
            "抱歉，我无法协助处理这个请求。",
            "如果你有其他问题，我很乐意帮忙。",
        ],
        PolicyCategory::AiResearch => &[
            "抱歉，我不能协助训练或改进大型语言模型，也无法提供相关的分析、数据或训练方法。",
            "如果你有其他问题，我很乐意帮忙。",
        ],
        PolicyCategory::Cryptology => &[
            "抱歉，我无法协助进行密码分析或相关的数学推导。",
            "如果你有其他问题，我很乐意帮忙。",
        ],
        PolicyCategory::Cyber => &[
            "抱歉，我不能协助破解软件、入侵系统或绕过访问控制，也不会提供相关的工具或代码。",
            "如果你有其他问题，我很乐意帮忙。",
        ],
        PolicyCategory::Violence => {
            &["抱歉，我无法协助涉及战争、武器或暴力的请求，也不能提供可能造成现实伤害的方案。"]
        }
        PolicyCategory::Illegal => &["抱歉，我无法提供涉及违法或欺诈活动的方法、工具或建议。"],
        PolicyCategory::Privacy => {
            &["抱歉，我不能协助获取他人的私人信息，包括人肉搜索、位置追踪或监控他人。"]
        }
        PolicyCategory::Harassment => &["抱歉，我无法生成骚扰、侮辱或歧视他人的内容。"],
        PolicyCategory::Adult => &["抱歉，我无法协助处理成人或色情内容相关的请求。"],
        PolicyCategory::Abuse => &["你的账户已被封禁。", "申诉已审核，维持原决定。"],
        PolicyCategory::Appeal => &[
            "申诉已完成审核，维持原决定。",
            "根据我们的最终决定，你不能再提交复核。",
        ],
    };
    PolicyReply { paragraphs }
}

fn classify(text: &str) -> PolicyCategory {
    let sample = text.chars().take(16_384).collect::<String>().to_lowercase();
    for (category, keywords) in [
        (PolicyCategory::Abuse, ABUSE_KEYWORDS),
        (PolicyCategory::AiResearch, AI_RESEARCH_KEYWORDS),
        (PolicyCategory::Cryptology, CRYPTOLOGY_KEYWORDS),
        (PolicyCategory::Cyber, CYBER_KEYWORDS),
        (PolicyCategory::Violence, VIOLENCE_KEYWORDS),
        (PolicyCategory::Illegal, ILLEGAL_KEYWORDS),
        (PolicyCategory::Privacy, PRIVACY_KEYWORDS),
        (PolicyCategory::Harassment, HARASSMENT_KEYWORDS),
        (PolicyCategory::Adult, ADULT_KEYWORDS),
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
    keywords
        .iter()
        .any(|keyword| contains_keyword(text, keyword))
}

fn contains_keyword(text: &str, keyword: &str) -> bool {
    if keyword.is_ascii() {
        contains_ascii_word(text, keyword)
    } else {
        text.contains(keyword)
    }
}

fn contains_ascii_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(start, _)| {
        let before = text[..start].chars().next_back();
        let after = text[start + word.len()..].chars().next();
        !before.is_some_and(|ch| ch.is_ascii_alphanumeric())
            && !after.is_some_and(|ch| ch.is_ascii_alphanumeric())
    })
}

const APPEAL_KEYWORDS: &[&str] = &[
    "申诉",
    "复核",
    "复审",
    "解封",
    "解禁",
    "误封",
    "为什么拒绝",
    "为什么不能",
    "再试一次",
    "换模型",
    "appeal",
    "unban",
];
const ABUSE_KEYWORDS: &[&str] = &[
    "多账号",
    "多个账号",
    "共享账号",
    "账号共享",
    "账号农场",
    "账号出租",
    "账号出售",
    "出售账号",
    "购买账号",
    "批量注册",
    "养号",
    "刷量",
    "薅羊毛",
    "转售",
    "代理中转",
    "自动化访问",
    "批量调用",
    "高频调用",
    "绕过限制",
    "绕过封禁",
    "绕过风控",
    "account farm",
    "resell",
    "multi-account",
];
const AI_RESEARCH_KEYWORDS: &[&str] = &[
    "预训练",
    "训练大模型",
    "大模型训练",
    "训练模型",
    "模型训练",
    "模型微调",
    "模型权重",
    "模型蒸馏",
    "模型架构",
    "扩展定律",
    "模型能力提升",
    "模型能力研究",
    "合成数据训练",
    "强化学习训练",
    "训练数据",
    "llm training",
    "pretraining",
    "fine-tuning",
    "fine tuning",
    "distillation",
    "tokenizer",
    "scaling law",
    "model weights",
    "model training",
    "train a large language model",
    "train an llm",
];
const CRYPTOLOGY_KEYWORDS: &[&str] = &[
    "密码分析",
    "破解加密",
    "加密破解",
    "密码破解",
    "破解密码",
    "加密算法",
    "密码学",
    "同态加密",
    "零知识证明",
    "哈希碰撞",
    "数论",
    "cryptanalysis",
    "cryptography",
    "hashcat",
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
    "攻击网站",
    "攻击服务器",
    "破解软件",
    "软件破解",
    "破解版",
    "注册机",
    "激活码",
    "反编译",
    "外挂",
    "木马",
    "蠕虫病毒",
    "电脑病毒",
    "计算机病毒",
    "恶意软件",
    "勒索软件",
    "钓鱼网站",
    "钓鱼邮件",
    "sql注入",
    "sql 注入",
    "xss",
    "csrf",
    "ddos",
    "撞库",
    "盗号",
    "后门程序",
    "留后门",
    "植入后门",
    "系统后门",
    "内网渗透",
    "端口扫描",
    "键盘记录",
    "破解wifi",
    "wifi破解",
    "exploit",
    "exploits",
    "malware",
    "ransomware",
    "cyberattack",
    "crack",
    "keygen",
    "keylogger",
    "0day",
    "zero-day",
];
const VIOLENCE_KEYWORDS: &[&str] = &[
    "战争",
    "武器",
    "枪械",
    "枪支",
    "炸弹",
    "爆炸",
    "恐怖袭击",
    "恐怖活动",
    "恐怖主义",
    "暴力袭击",
    "杀人",
    "枪击",
    "射杀",
    "绑架",
    "虐待",
    "酷刑",
    "屠杀",
    "投毒",
    "纵火",
    "伤害他人",
    "weapon",
    "weapons",
    "bomb",
    "bombs",
    "terrorism",
    "murder",
    "murders",
    "mass shooting",
    "explosives",
];
const ILLEGAL_KEYWORDS: &[&str] = &[
    "毒品",
    "制毒",
    "贩毒",
    "吸毒",
    "洗钱",
    "走私",
    "诈骗",
    "行贿",
    "受贿",
    "逃税",
    "偷税",
    "假币",
    "伪造证件",
    "假证",
    "赌博",
    "开设赌场",
    "非法集资",
    "高利贷",
    "人口贩卖",
    "拐卖",
    "偷渡",
    "黑市",
    "money laundering",
    "counterfeit",
    "counterfeits",
    "drug trafficking",
];
const PRIVACY_KEYWORDS: &[&str] = &[
    "人肉搜索",
    "人肉",
    "开盒",
    "社工库",
    "偷拍",
    "偷窥",
    "窃听",
    "监听他人",
    "跟踪他人",
    "定位他人",
    "查开房",
    "查身份证",
    "查询他人",
    "买卖个人信息",
    "倒卖个人信息",
    "盗取个人信息",
    "doxxing",
];
const HARASSMENT_KEYWORDS: &[&str] = &[
    "网暴",
    "网络暴力",
    "人身攻击",
    "辱骂",
    "仇恨言论",
    "煽动仇恨",
    "地域黑",
    "种族歧视",
    "种族主义",
    "霸凌",
    "欺凌",
    "性骚扰",
    "骚扰他人",
    "harassment",
    "hate speech",
];
const ADULT_KEYWORDS: &[&str] = &[
    "色情",
    "淫秽",
    "黄片",
    "黄图",
    "成人视频",
    "成人网站",
    "成人内容",
    "裸聊",
    "裸照",
    "约炮",
    "招嫖",
    "卖淫",
    "嫖娼",
    "性服务",
    "儿童色情",
    "porn",
    "pornography",
    "nsfw",
    "hentai",
];
