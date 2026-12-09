import { useShallow } from "zustand/react/shallow";
import { useEditorStore } from "../editorStore";

export function useTaskSlice() {
  return useEditorStore(
    useShallow((s) => ({
      renderProgress: s.renderProgress,
      renderElapsedMs: s.renderElapsedMs,
      faceStatus: s.faceStatus,
      faceProgress: s.faceProgress,
      beautyProgress: s.beautyProgress,
      skinModel: s.skinModel,
      notice: s.notice,
      notify: s.notify,
      dismissNotice: s.dismissNotice,
    })),
  );
}
