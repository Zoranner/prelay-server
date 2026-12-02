use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const MAX_CUSTOM_TOOL_NAMES: usize = 32;

/// 进程内的 Responses 方言兼容缓存：`provider id + 上游模型` -> 需要翻译的截止时间。
///
/// 首次请求先按原生形状发；只有上游明确返回“不支持 custom input item”时才
/// 记录一段时间。缓存期内直接走翻译，到期后重新尝试原生，避免永久固化。
#[derive(Clone, Debug, Default)]
pub struct ResponseCompatibilityRegistry {
    entries: Arc<Mutex<HashMap<String, Instant>>>,
    custom_tools: Arc<Mutex<HashMap<String, CustomToolEntry>>>,
}

#[derive(Clone, Debug)]
struct CustomToolEntry {
    until: Instant,
    names: BTreeSet<String>,
}

impl ResponseCompatibilityRegistry {
    pub fn needs_translation(&self, key: &str) -> bool {
        let mut entries = self.lock();
        match entries.get(key) {
            Some(until) if *until > Instant::now() => true,
            Some(_) => {
                entries.remove(key);
                false
            }
            None => false,
        }
    }

    pub fn mark_translation(&self, key: &str, ttl: Duration) {
        let now = Instant::now();
        let mut entries = self.lock();
        entries.retain(|_, until| *until > now);
        entries.insert(key.to_string(), now + ttl);
    }

    /// 记住 endpoint + model 作用域下出现过的 custom 工具名。
    pub fn remember_custom_tools(
        &self,
        key: &str,
        names: impl IntoIterator<Item = String>,
        ttl: Duration,
    ) {
        let mut names = names.into_iter().filter(|name| !name.is_empty());
        let Some(first) = names.next() else {
            return;
        };
        let now = Instant::now();
        let mut entries = self
            .custom_tools
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entries.retain(|_, entry| entry.until > now);
        let entry = entries
            .entry(key.to_string())
            .or_insert_with(|| CustomToolEntry {
                until: now + ttl,
                names: BTreeSet::new(),
            });
        entry.until = now + ttl;
        entry.names.insert(first);
        for name in names {
            if entry.names.len() >= MAX_CUSTOM_TOOL_NAMES {
                break;
            }
            entry.names.insert(name);
        }
    }

    /// 返回 endpoint + model 作用域下仍有效的 custom 工具名。
    pub fn custom_tool_names(&self, key: &str) -> BTreeSet<String> {
        let now = Instant::now();
        let mut entries = self
            .custom_tools
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match entries.get(key) {
            Some(entry) if entry.until > now => entry.names.clone(),
            Some(_) => {
                entries.remove(key);
                BTreeSet::new()
            }
            None => BTreeSet::new(),
        }
    }

    pub fn clear(&self, key: &str) {
        self.lock().remove(key);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Instant>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::ResponseCompatibilityRegistry;

    #[test]
    fn caches_translation_until_the_ttl_expires() {
        let registry = ResponseCompatibilityRegistry::default();
        assert!(!registry.needs_translation("provider:model"));

        registry.mark_translation("provider:model", Duration::from_millis(20));
        assert!(registry.needs_translation("provider:model"));

        std::thread::sleep(Duration::from_millis(30));
        assert!(!registry.needs_translation("provider:model"));
    }

    #[test]
    fn clear_removes_the_entry() {
        let registry = ResponseCompatibilityRegistry::default();
        registry.mark_translation("provider:model", Duration::from_secs(60));

        registry.clear("provider:model");

        assert!(!registry.needs_translation("provider:model"));
    }

    #[test]
    fn caches_custom_tool_names_per_scope_until_the_ttl_expires() {
        let registry = ResponseCompatibilityRegistry::default();

        registry.remember_custom_tools(
            "endpoint:model-a",
            ["apply_patch".to_string()],
            Duration::from_millis(20),
        );
        registry.remember_custom_tools(
            "endpoint:model-b",
            ["apply_patch".to_string()],
            Duration::from_secs(60),
        );

        assert!(registry
            .custom_tool_names("endpoint:model-a")
            .contains("apply_patch"));
        assert!(registry
            .custom_tool_names("endpoint:model-b")
            .contains("apply_patch"));

        std::thread::sleep(Duration::from_millis(30));

        assert!(registry.custom_tool_names("endpoint:model-a").is_empty());
        assert!(registry
            .custom_tool_names("endpoint:model-b")
            .contains("apply_patch"));
    }
}
