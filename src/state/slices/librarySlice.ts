import { useShallow } from "zustand/react/shallow";
import { selectActivePhoto, useEditorStore } from "../editorStore";

export function useLibrarySlice() {
  const activePhoto = useEditorStore(selectActivePhoto);
  const slices = useEditorStore(
    useShallow((s) => ({
      photos: s.photos,
      activeId: s.activeId,
      importing: s.importing,
      unsaved: s.unsaved,
      setActive: s.setActive,
      addPhotos: s.addPhotos,
      removePhoto: s.removePhoto,
      setImporting: s.setImporting,
    })),
  );
  return { ...slices, activePhoto };
}
