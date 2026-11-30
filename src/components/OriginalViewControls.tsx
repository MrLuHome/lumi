import { Eye, EyeOff, RotateCcw } from "lucide-react";
import { useMemo } from "react";
import { useEditorStore } from "../state/editorStore";
import { DEFAULT_PARAMS, isNeutral } from "../state/params";
import { resolveOriginalView, type OriginalViewState } from "../state/originalView";

/**
 * 「查看原图 / 看修图结果」+「还原到精修前」的**纯展示**层。
 *
 * 与 store 解耦的理由有两个，都是实测踩出来的：
 * 1. 组件必须能被单测直接驱动——SSR 下 zustand 只给初始 state，测不到任何场景；
 * 2. `selectOriginalView` 每次返回新对象，直接当 zustand selector 会触发
 *    「getSnapshot 不稳定」警告，故选进组件后再算。
 *
 * 三条硬约束（都是验收项）：
 * - **始终可见**：不靠 hover、不靠条件渲染，没有照片时也在（禁用态）；
 * - **状态明确**：文案说的是「点了会怎样」，右侧永远标着「当前：…」；
 * - **与空格同步**：两者共用 `resolveOriginalView` 一份判定。
 */
export function OriginalViewBar({
  view,
  canRevert,
  compact = false,
  className = "",
  onToggle,
  onRevert,
  onDisabled,
}: {
  view: OriginalViewState;
  canRevert: boolean;
  compact?: boolean;
  className?: string;
  onToggle: () => void;
  onRevert: () => void;
  onDisabled: (reason: string) => void;
}) {
  return (
    <div
      className={`original-view ${compact ? "is-compact" : ""} ${className}`.trim()}
      role="group"
      aria-label="原图与修图结果对比"
    >
      <button
        type="button"
        className={`btn original-view-toggle ${view.showingOriginal ? "btn-active" : ""}`}
        // 禁用时不隐藏：一直可见，只是点不动，并用 title / 下方文案说明原因。
        disabled={!view.enabled}
        aria-pressed={view.showingOriginal}
        aria-label={view.label}
        title={view.reason ?? `${view.label}（按住空格也可以临时查看）`}
        onClick={() => {
          if (!view.enabled) {
            if (view.reason) onDisabled(view.reason);
            return;
          }
          onToggle();
        }}
      >
        {view.showingOriginal ? <EyeOff size={13} /> : <Eye size={13} />}
        {view.label}
      </button>

      {/* 状态徽标：任何时候都明确告诉用户在看的到底是哪一张。 */}
      <span
        className={`original-view-state ${view.showingOriginal ? "is-original" : "is-result"}`}
        role="status"
        aria-live="polite"
      >
        {view.showingOriginal ? "当前：原图" : view.enabled ? "当前：修图结果" : "当前：原图"}
      </span>

      <button
        type="button"
        className="btn original-view-revert"
        disabled={!canRevert}
        title={
          canRevert
            ? "放弃本次精修，回到精修前的参数（⌘Z 可撤销这一步）"
            : REVERT_UNAVAILABLE_REASON
        }
        onClick={() => {
          if (!canRevert) {
            onDisabled(REVERT_UNAVAILABLE_REASON);
            return;
          }
          onRevert();
        }}
      >
        <RotateCcw size={12} />
        还原原图
      </button>

      {!view.enabled && view.reason ? (
        <span className="original-view-reason">{view.reason}</span>
      ) : null}
    </div>
  );
}

export const REVERT_UNAVAILABLE_REASON = "没有可还原的修图结果：先执行一次一键精修";

/** 连接层：从 store 取当前照片的状态，交给纯展示层。 */
export function OriginalViewControls({
  compact = false,
  className = "",
}: {
  compact?: boolean;
  className?: string;
}) {
  const hasPhoto = useEditorStore((state) => Boolean(state.activeId));
  const paramsNeutral = useEditorStore((state) => {
    const id = state.activeId;
    if (!id) return true;
    return isNeutral(state.params[id] ?? DEFAULT_PARAMS);
  });
  const pinned = useEditorStore((state) => state.originalPinned);
  const holdOriginal = useEditorStore((state) => state.holdOriginal);
  const retouchApplied = useEditorStore(
    (state) => Boolean(state.activeId && state.oneClick.applied?.photoId === state.activeId),
  );
  const hasBaseline = useEditorStore(
    (state) => Boolean(state.activeId && state.retouchBaseline[state.activeId]),
  );
  const toggleOriginalView = useEditorStore((state) => state.toggleOriginalView);
  const revertToBeforeRetouch = useEditorStore((state) => state.revertToBeforeRetouch);
  const notify = useEditorStore((state) => state.notify);

  const view = useMemo(
    () =>
      resolveOriginalView({
        hasPhoto,
        paramsNeutral,
        pinned,
        holdOriginal,
        retouchApplied,
        hasBaseline,
      }),
    [hasPhoto, paramsNeutral, pinned, holdOriginal, retouchApplied, hasBaseline],
  );

  return (
    <OriginalViewBar
      view={view}
      canRevert={hasPhoto && hasBaseline}
      compact={compact}
      className={className}
      onToggle={toggleOriginalView}
      onRevert={revertToBeforeRetouch}
      onDisabled={(reason) => notify("info", reason)}
    />
  );
}
