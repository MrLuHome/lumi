import { useShallow } from "zustand/react/shallow";
import {
  selectActiveBodyAdjust,
  selectActiveFaces,
  selectActiveParams,
  selectCanRedo,
  selectCanUndo,
  useEditorStore,
} from "../editorStore";

export function useRetouchSlice() {
  const activeParams = useEditorStore(selectActiveParams);
  const activeFaces = useEditorStore(selectActiveFaces);
  const activeBody = useEditorStore(selectActiveBodyAdjust);
  const canUndo = useEditorStore(selectCanUndo);
  const canRedo = useEditorStore(selectCanRedo);

  const slices = useEditorStore(
    useShallow((s) => ({
      paramsById: s.params,
      facesById: s.faces,
      oneClick: s.oneClick,
      bodySubjectId: s.bodySubjectId,
      canPaste: Boolean(s.clipboard),
      updateParams: s.updateParams,
      updateFaceBeauty: s.updateFaceBeauty,
      setFaceEnabled: s.setFaceEnabled,
      updateFaceShape: s.updateFaceShape,
      updateBodyShape: s.updateBodyShape,
      updateBody: s.updateBody,
      applyExternalParams: s.applyExternalParams,
      setFaces: s.setFaces,
      undo: s.undo,
      redo: s.redo,
      copyParams: s.copyParams,
      pasteParams: s.pasteParams,
      resetAll: s.resetAll,
    })),
  );

  return {
    ...slices,
    activeParams,
    activeFaces,
    activeBody,
    canUndo,
    canRedo,
  };
}
