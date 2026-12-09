import {
  applyProjectChangeset,
  openProject,
  saveProject,
  setUnsavedChanges,
} from "../lib/backend";
import type {
  ChangeSet,
  ProjectDoc,
  ProjectOpenResult,
  ProjectSaved,
} from "../types";

export const ProjectService = {
  open: (path?: string): Promise<ProjectOpenResult> => openProject(path),
  save: (doc: ProjectDoc, path?: string): Promise<ProjectSaved> =>
    saveProject(doc, path),
  applyChangeset: (path: string, changeset: ChangeSet): Promise<ProjectSaved> =>
    applyProjectChangeset(path, changeset),
  setUnsaved: (unsaved: boolean): Promise<void> => setUnsavedChanges(unsaved),
};
