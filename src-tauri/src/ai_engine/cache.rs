//! 有预算的通用结果缓存（阶段 1 基础设施）。
//!
//! 阶段 0/V3 已经验证：推理结果缓存能把渲染从 2.1s 降到 0.24s。但此前缓存
//! 逻辑只存在于 `perception::cache`（分割专用）。阶段 2 的局部修复、阶段 4 的
//! 天空分割都需要「按内容指纹识别、按字节预算淘汰、能报命中统计」的通用缓存，
//! 这里提供一份，避免每个功能各写一套。
//!
//! 特点：
//! - 键必须是内容指纹（图像尺寸 + 几何 + 采样像素哈希），**不要用文件路径**：
//!   同一张图重新打开、改名、复制都应命中；
//! - 预算按字节数而非 entry 数，重结果（大蒙版）不会把预算吃光；
//! - LRU 淘汰，命中/未命中/淘汰都能查询，方便在质量报告里说明「为什么这次很慢」。

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Mutex;

/// 缓存统计快照。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub entries: usize,
    pub bytes: usize,
    pub budget: usize,
    pub evictions: u64,
}

impl CacheStats {
    pub fn hit_rate(&self) -> f32 {
        let total = self.hits + self.misses;
        if total == 0 {
            0.0
        } else {
            self.hits as f32 / total as f32
        }
    }
}

struct Slot<V> {
    value: V,
    size: usize,
    last_used: u64,
}

/// 按字节预算淘汰的 LRU 缓存。
pub struct BudgetCache<K, V> {
    entries: HashMap<K, Slot<V>>,
    clock: u64,
    bytes: usize,
    budget: usize,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl<K: Eq + Hash + Clone, V> BudgetCache<K, V> {
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
            bytes: 0,
            budget: budget_bytes.max(1),
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    pub fn budget(&self) -> usize {
        self.budget
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    pub fn get(&mut self, key: &K) -> Option<&V> {
        self.clock += 1;
        let clock = self.clock;
        match self.entries.get_mut(key) {
            Some(slot) => {
                slot.last_used = clock;
                self.hits += 1;
                Some(&slot.value)
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    /// 插入结果。`size_bytes` 是 `value` 的内存估算，用于预算与淘汰。
    /// 单条结果超过预算时直接拒绝（返回 false），避免一条把整个缓存挤空。
    pub fn insert(&mut self, key: K, value: V, size_bytes: usize) -> bool {
        if size_bytes > self.budget {
            self.misses += 1;
            return false;
        }
        self.clock += 1;
        let slot = Slot {
            value,
            size: size_bytes,
            last_used: self.clock,
        };
        if let Some(old) = self.entries.insert(key, slot) {
            self.bytes = self.bytes.saturating_sub(old.size);
        }
        self.bytes += size_bytes;
        self.evict_to_budget();
        true
    }

    /// 容量/预算不足时淘汰最久未使用项。
    fn evict_to_budget(&mut self) {
        while self.bytes > self.budget && !self.entries.is_empty() {
            let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, slot)| slot.last_used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(slot) = self.entries.remove(&victim) {
                self.bytes = self.bytes.saturating_sub(slot.size);
                self.evictions += 1;
            }
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    pub fn stats(&self) -> CacheStats {
        CacheStats {
            hits: self.hits,
            misses: self.misses,
            entries: self.entries.len(),
            bytes: self.bytes,
            budget: self.budget,
            evictions: self.evictions,
        }
    }
}

/// 线程安全的缓存包装：命令层多线程调用时用这个。
pub struct SharedCache<K, V> {
    inner: Mutex<BudgetCache<K, V>>,
}

impl<K: Eq + Hash + Clone, V: Clone> SharedCache<K, V> {
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            inner: Mutex::new(BudgetCache::new(budget_bytes)),
        }
    }

    pub fn get(&self, key: &K) -> Option<V> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.get(key).cloned()
    }

    pub fn insert(&self, key: K, value: V, size_bytes: usize) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.insert(key, value, size_bytes)
    }

    pub fn stats(&self) -> CacheStats {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_and_miss_are_counted() {
        let mut cache = BudgetCache::new(1024);
        assert!(cache.get(&"a").is_none());
        cache.insert("a", vec![1u8; 10], 10);
        assert!(cache.get(&"a").is_some());
        let stats = cache.stats();
        assert_eq!(stats.hits, 1);
        assert_eq!(stats.misses, 1);
        assert_eq!(stats.entries, 1);
        assert_eq!(stats.bytes, 10);
        assert!((stats.hit_rate() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn budget_evicts_least_recently_used() {
        let mut cache = BudgetCache::new(30);
        cache.insert("a", 1u32, 10);
        cache.insert("b", 2u32, 10);
        cache.insert("c", 3u32, 10);
        // 访问 a，使其成为最近使用。
        assert!(cache.get(&"a").is_some());
        cache.insert("d", 4u32, 10);
        assert_eq!(cache.len(), 3);
        assert!(cache.contains(&"a"));
        assert!(!cache.contains(&"b"), "最久未使用的 b 应先被淘汰");
        assert_eq!(cache.stats().evictions, 1);
    }

    #[test]
    fn oversized_entry_is_rejected() {
        let mut cache = BudgetCache::new(16);
        assert!(!cache.insert("huge", vec![0u8; 32], 32));
        assert!(cache.is_empty());
        assert_eq!(cache.stats().bytes, 0);
    }

    #[test]
    fn insert_same_key_replaces_size() {
        let mut cache = BudgetCache::new(100);
        cache.insert("a", vec![0u8; 10], 10);
        cache.insert("a", vec![0u8; 40], 40);
        assert_eq!(cache.stats().bytes, 40);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn shared_cache_is_usable_across_threads() {
        let cache = std::sync::Arc::new(SharedCache::<u32, String>::new(1024));
        let mut handles = Vec::new();
        for index in 0..4u32 {
            let cache = cache.clone();
            handles.push(std::thread::spawn(move || {
                cache.insert(index, format!("value-{index}"), 64);
                assert_eq!(cache.get(&index).unwrap(), format!("value-{index}"));
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(cache.stats().entries, 4);
    }
}
