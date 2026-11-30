import { useEditorStore } from "../state/editorStore";
import { DEFAULT_PARAMS, isNeutral } from "../state/params";
import { resolveOriginalView, type OriginalViewState } from "../state/originalView";

/**
 * 「原图 / 修图结果」的统一读取入口。
 *
 * **为什么需要这个 hook**：`resolveOriginalView` 返回对象。如果直接写成
 * `useEditorStore(selectOriginalView)`，zustand v5 的 `useSyncExternalStore`
 * 会认为快照一直在变，触发无限重渲染 —— 表现就是启动后整页黑屏
 * （控制台伴随 "The result of getSnapshot should be cached"）。
 *
 * 这里只订阅**基本类型**（boolean），把对象合成留给 `resolveOriginalView`
 * 自己的引用缓存。两条入口（按钮 / 空格）读同一份结果，状态天然一致。
 */
export function useOriginalView(): OriginalViewState {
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

  return resolveOriginalView({
    hasPhoto,
    paramsNeutral,
    pinned,
    holdOriginal,
    retouchApplied,
    hasBaseline,
  });
}
