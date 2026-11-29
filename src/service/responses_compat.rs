use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// 进程内的 Responses 方言兼容缓存：`provider id + 上游模型` -> 需要翻译的截止时间。
///
/// 首次请求先按原生形状发；只有上游明确返回“不支持 custom input item”时才
/// 记录一段时间。缓存期内直接走翻译，到期后重新尝试原生，避免永久固化。
#[derive(Clone, Debug, Default)]
pub struct ResponseCompatibilityRegistry {
    entries: Arc<Mutex<HashMap<String, Instant>>>,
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
}
