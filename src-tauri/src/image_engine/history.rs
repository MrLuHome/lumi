//! History Engine：统一撤销 / 重做的后端栈。
//!
//! 阶段 1 之前撤销完全由前端快照实现（`src/state/history.ts`），后端只负责渲染，
//! 无法覆盖导出、批量、RAW 开发等非参数操作。这里提供统一的后端历史栈：
//!
//! - 每个 entry 记录「标签 + 完整 `EditParams` 快照」，撤销/重做就是把参数恢复；
//! - 新操作入栈时截断 redo 分支（标准编辑语义）；
//! - 容量上限按 entry 数（默认 200），超出淘汰最旧，光标同步左移；
//! - 与当前 entry 完全相同的参数不重复入栈（避免滑杆每像素产生一次历史）；
//! - `jump_to` 支持 UI 的历史列表直接跳转。
//!
//! 说明：快照只存参数（几 KB），不存像素；像素级历史（修复/抠图结果）在阶段 2
//! 通过 `EditParams` 中的操作记录 + 可重复执行渲染来实现，不做像素回放。

use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::image_engine::params::EditParams;

/// 默认容量。
pub const DEFAULT_CAPACITY: usize = 200;

/// 一条历史记录。
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    pub id: u64,
    /// 人类可读的操作名（例如「曝光 +10」「去路人」）。
    pub label: String,
    pub params: EditParams,
    pub created_ms: u64,
}

/// 历史列表元数据（给 UI 展示，不含完整参数）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntryMeta {
    pub id: u64,
    pub label: String,
    pub created_ms: u64,
    /// 该 entry 在栈中的位置。
    pub index: usize,
    /// 是否为当前光标所在 entry。
    pub active: bool,
}

/// 统一历史栈。
#[derive(Debug, Clone)]
pub struct HistoryStack {
    entries: VecDeque<HistoryEntry>,
    cursor: usize,
    capacity: usize,
    next_id: u64,
}

impl HistoryStack {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            cursor: 0,
            capacity: capacity.max(1),
            next_id: 1,
        }
    }

    /// 用初始参数建栈（打开项目时的第一个 entry）。
    pub fn with_initial(params: EditParams) -> Self {
        let mut stack = Self::new(DEFAULT_CAPACITY);
        stack.push("打开项目", params);
        stack
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 当前光标位置（0 表示还没有任何记录）。
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor + 1 < self.entries.len()
    }

    pub fn current(&self) -> Option<&HistoryEntry> {
        if self.entries.is_empty() {
            return None;
        }
        self.entries.get(self.cursor)
    }

    pub fn current_params(&self) -> Option<&EditParams> {
        self.current().map(|entry| &entry.params)
    }

    /// 入栈一条新记录。返回 false 表示与当前参数相同、被忽略。
    pub fn push(&mut self, label: impl Into<String>, params: EditParams) -> bool {
        if let Some(current) = self.current() {
            if current.params == params {
                return false;
            }
        }
        // 截断 redo 分支。
        while self.entries.len() > self.cursor + 1 {
            self.entries.pop_back();
        }
        let entry = HistoryEntry {
            id: self.next_id,
            label: label.into(),
            params,
            created_ms: now_ms(),
        };
        self.next_id += 1;
        self.entries.push_back(entry);
        self.cursor = self.entries.len() - 1;
        while self.entries.len() > self.capacity {
            self.entries.pop_front();
            self.cursor = self.cursor.saturating_sub(1);
        }
        true
    }

    /// 撤销一步，返回撤销后应恢复的参数。
    pub fn undo(&mut self) -> Option<&HistoryEntry> {
        if !self.can_undo() {
            return None;
        }
        self.cursor -= 1;
        self.current()
    }

    /// 重做一步，返回重做后应恢复的参数。
    pub fn redo(&mut self) -> Option<&HistoryEntry> {
        if !self.can_redo() {
            return None;
        }
        self.cursor += 1;
        self.current()
    }

    /// 直接跳到第 index 条记录（0 基）。
    pub fn jump_to(&mut self, index: usize) -> Option<&HistoryEntry> {
        if index >= self.entries.len() {
            return None;
        }
        self.cursor = index;
        self.current()
    }

    /// 用于 UI 的历史列表。
    pub fn meta(&self) -> Vec<HistoryEntryMeta> {
        self.entries
            .iter()
            .enumerate()
            .map(|(index, entry)| HistoryEntryMeta {
                id: entry.id,
                label: entry.label.clone(),
                created_ms: entry.created_ms,
                index,
                active: index == self.cursor,
            })
            .collect()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.cursor = 0;
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params_with_exposure(exposure: f32) -> EditParams {
        EditParams {
            exposure,
            ..EditParams::default()
        }
    }

    #[test]
    fn push_undo_redo_roundtrip() {
        let mut stack = HistoryStack::new(10);
        assert!(!stack.can_undo());
        stack.push("打开", params_with_exposure(0.0));
        stack.push("曝光 +10", params_with_exposure(10.0));
        stack.push("曝光 +20", params_with_exposure(20.0));
        assert_eq!(stack.len(), 3);
        assert_eq!(stack.cursor(), 2);
        assert_eq!(stack.current_params().unwrap().exposure, 20.0);
        assert_eq!(stack.undo().unwrap().params.exposure, 10.0);
        assert_eq!(stack.undo().unwrap().params.exposure, 0.0);
        assert!(stack.undo().is_none());
        assert_eq!(stack.redo().unwrap().params.exposure, 10.0);
        assert_eq!(stack.redo().unwrap().params.exposure, 20.0);
        assert!(stack.redo().is_none());
    }

    #[test]
    fn push_truncates_redo_branch() {
        let mut stack = HistoryStack::new(10);
        stack.push("a", params_with_exposure(1.0));
        stack.push("b", params_with_exposure(2.0));
        stack.push("c", params_with_exposure(3.0));
        stack.undo();
        stack.undo();
        // 光标在 a（exposure=1），再入栈应截断 b、c。
        stack.push("d", params_with_exposure(4.0));
        assert_eq!(stack.len(), 2);
        assert_eq!(stack.current_params().unwrap().exposure, 4.0);
        assert!(!stack.can_redo());
    }

    #[test]
    fn duplicate_params_are_ignored() {
        let mut stack = HistoryStack::new(10);
        stack.push("a", params_with_exposure(1.0));
        assert!(!stack.push("a again", params_with_exposure(1.0)));
        assert_eq!(stack.len(), 1);
    }

    #[test]
    fn capacity_evicts_oldest_and_keeps_cursor_valid() {
        let mut stack = HistoryStack::new(3);
        for value in 0..5 {
            stack.push(format!("v{value}"), params_with_exposure(value as f32));
        }
        assert_eq!(stack.len(), 3);
        // 最新三条是 2、3、4。
        assert_eq!(stack.current_params().unwrap().exposure, 4.0);
        assert_eq!(stack.cursor(), 2);
        assert_eq!(stack.undo().unwrap().params.exposure, 3.0);
        assert_eq!(stack.undo().unwrap().params.exposure, 2.0);
        assert!(stack.undo().is_none());
    }

    #[test]
    fn jump_to_clamps_to_existing_entries() {
        let mut stack = HistoryStack::new(10);
        stack.push("a", params_with_exposure(1.0));
        stack.push("b", params_with_exposure(2.0));
        assert_eq!(stack.jump_to(0).unwrap().params.exposure, 1.0);
        assert!(stack.can_redo());
        assert!(stack.jump_to(5).is_none());
        assert_eq!(stack.current_params().unwrap().exposure, 1.0);
    }

    #[test]
    fn meta_marks_active_entry() {
        let mut stack = HistoryStack::new(10);
        stack.push("a", params_with_exposure(1.0));
        stack.push("b", params_with_exposure(2.0));
        let meta = stack.meta();
        assert_eq!(meta.len(), 2);
        assert!(!meta[0].active);
        assert!(meta[1].active);
        assert_eq!(meta[1].label, "b");
        stack.undo();
        let meta = stack.meta();
        assert!(meta[0].active);
        assert!(!meta[1].active);
    }

    #[test]
    fn with_initial_creates_single_entry() {
        let stack = HistoryStack::with_initial(params_with_exposure(5.0));
        assert_eq!(stack.len(), 1);
        assert_eq!(stack.cursor(), 0);
        assert!(!stack.can_undo());
        assert_eq!(stack.current_params().unwrap().exposure, 5.0);
    }
}
