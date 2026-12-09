import { useShallow } from "zustand/react/shallow";
import { useEditorStore } from "../editorStore";

export function useExportSlice() {
  return useEditorStore(
    useShallow((s) => ({
      exporting: s.exporting,
      exportSettings: s.exportSettings,
      computePreference: s.computePreference,
      setExportSettings: s.setExportSettings,
    })),
  );
}
