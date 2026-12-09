import { useShallow } from "zustand/react/shallow";
import { useEditorStore } from "../editorStore";

export function useViewportSlice() {
  return useEditorStore(
    useShallow((s) => ({
      zoom: s.zoom,
      pan: s.pan,
      compareMode: s.compareMode,
      compareSplit: s.compareSplit,
      originalPinned: s.originalPinned,
      setZoom: s.setZoom,
      setPan: s.setPan,
      setViewport: s.setViewport,
      setCompareMode: s.setCompareMode,
      setCompareSplit: s.setCompareSplit,
      setHoldOriginal: s.setHoldOriginal,
      setOriginalPinned: s.setOriginalPinned,
    })),
  );
}
