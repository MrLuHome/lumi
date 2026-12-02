export interface HistoryEntry<T> {
  state: T;
  label: string;
  at: number;
}

export interface HistoryStack<T> {
  past: HistoryEntry<T>[];
  future: HistoryEntry<T>[];
  limit: number;
}

export const DEFAULT_HISTORY_LIMIT = 100;

export function createHistory<T>(limit = DEFAULT_HISTORY_LIMIT): HistoryStack<T> {
  return { past: [], future: [], limit };
}

/** 记录一次变更前的状态；任何新变更都会清空重做栈。 */
export function pushHistory<T>(
  stack: HistoryStack<T> | undefined,
  before: T,
  label: string,
  now = Date.now(),
): HistoryStack<T> {
  const base = stack ?? createHistory<T>();
  const past = [...base.past, { state: before, label, at: now }];
  while (past.length > base.limit) past.shift();
  return { past, future: [], limit: base.limit };
}

export interface HistoryStep<T> {
  history: HistoryStack<T>;
  state: T;
  label: string;
}

export function undoHistory<T>(
  stack: HistoryStack<T> | undefined,
  current: T,
  now = Date.now(),
): HistoryStep<T> | null {
  if (!stack || stack.past.length === 0) return null;
  const past = [...stack.past];
  const entry = past.pop();
  if (!entry) return null;
  const future = [{ state: current, label: entry.label, at: now }, ...stack.future];
  return { history: { past, future, limit: stack.limit }, state: entry.state, label: entry.label };
}

export function redoHistory<T>(
  stack: HistoryStack<T> | undefined,
  current: T,
  now = Date.now(),
): HistoryStep<T> | null {
  if (!stack || stack.future.length === 0) return null;
  const [entry, ...rest] = stack.future;
  if (!entry) return null;
  const past = [...stack.past, { state: current, label: entry.label, at: now }];
  while (past.length > stack.limit) past.shift();
  return { history: { past, future: rest, limit: stack.limit }, state: entry.state, label: entry.label };
}

export interface JumpStep<T> {
  history: HistoryStack<T>;
  state: T;
  label: string;
}

/**
 * 跳到 past[index].state 对应的状态（index = 0 表示第一次修改前的初始状态）。
 *
 * `past[i].state` 是「第 i+1 次修改发生之前」的状态；跳转时把当前状态与
 * 被跳过的所有步骤按顺序放进 future，所以跳转后仍能逐步重做回去
 * （语义与「连续撤销多次」一致，不会丢失历史）。
 */
export function jumpHistory<T>(
  stack: HistoryStack<T> | undefined,
  current: T,
  index: number,
  now = Date.now(),
): JumpStep<T> | null {
  if (!stack || !Number.isInteger(index)) return null;
  if (index < 0 || index >= stack.past.length) return null;
  const target = stack.past[index];
  if (!target) return null;
  const past = stack.past.slice(0, index);
  const future: HistoryEntry<T>[] = [];
  for (let cursor = index; cursor < stack.past.length - 1; cursor += 1) {
    const next = stack.past[cursor + 1];
    const step = stack.past[cursor];
    if (!next || !step) continue;
    future.push({ state: next.state, label: step.label, at: now });
  }
  const last = stack.past[stack.past.length - 1];
  if (!last) return null;
  future.push({ state: current, label: last.label, at: now });
  return {
    history: { past, future, limit: stack.limit },
    state: target.state,
    label: target.label,
  };
}

export function canUndo<T>(stack: HistoryStack<T> | undefined): boolean {
  return Boolean(stack && stack.past.length > 0);
}

export function canRedo<T>(stack: HistoryStack<T> | undefined): boolean {
  return Boolean(stack && stack.future.length > 0);
}
