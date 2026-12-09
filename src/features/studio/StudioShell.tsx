import { useCallback, useEffect, useState } from "react";
import { BatchWorkspace } from "../../components/BatchWorkspace";
import { ModelHubPanel } from "../../components/ModelHubPanel";
import { RawPanel } from "../../components/RawPanel";
import { Modal, ToastHost } from "../../design-system/primitives";
import { usePreviewRenderer } from "../../hooks/usePreviewRenderer";
import { formatDuration, formatFileSize } from "../../lib/format";
import { platformClass } from "../../lib/platform";
import { keyTargetShape, spaceHoldsOriginal } from "../../lib/shortcuts";
import {
  AIService,
  ImageService,
  ProjectService,
  isUserCancelled,
  toUserError,
} from "../../services";
import {
  selectActiveParams,
  selectActivePhoto,
  selectCanRedo,
  selectCanUndo,
  selectEffectUrl,
  useEditorStore,
} from "../../state/editorStore";
import { buildChangeSet, buildProjectDoc, buildProjectSnapshot, computeProjectId } from "../../state/project";
import { HeroCanvas } from "../canvas/HeroCanvas";
import { Filmstrip } from "../filmstrip/Filmstrip";
import { ProStudioPanel } from "../inspector/ProStudioPanel";
import { SmartRetouchPanel } from "../inspector/SmartRetouchPanel";
import { TopBar, type StudioMode } from "./TopBar";
import "./studio.css";

function newSaveRequestId(): string {
  const cryptoApi = globalThis.crypto;
  if (cryptoApi && typeof cryptoApi.randomUUID === "function") {
    return cryptoApi.randomUUID();
  }
  return `save-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

function baseName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

type ActiveModal = "batch" | "raw" | "models" | null;

export function StudioShell() {
  usePreviewRenderer();

  const [mode, setMode] = useState<StudioMode>("smart");
  const [modal, setModal] = useState<ActiveModal>(null);
  const [dragOver, setDragOver] = useState(false);

  const photos = useEditorStore((s) => s.photos);
  const activeId = useEditorStore((s) => s.activeId);
  const photo = useEditorStore(selectActivePhoto);
  const effectUrl = useEditorStore(selectEffectUrl);
  const paramsById = useEditorStore((s) => s.params);
  const facesById = useEditorStore((s) => s.faces);
  const canUndo = useEditorStore(selectCanUndo);
  const canRedo = useEditorStore(selectCanRedo);
  const canPaste = useEditorStore((s) => Boolean(s.clipboard));
  const unsaved = useEditorStore((s) => s.unsaved);
  const importing = useEditorStore((s) => s.importing);
  const exporting = useEditorStore((s) => s.exporting);
  const exportSettings = useEditorStore((s) => s.exportSettings);
  const notice = useEditorStore((s) => s.notice);
  const dismissNotice = useEditorStore((s) => s.dismissNotice);
  const renderElapsedMs = useEditorStore((s) => s.renderElapsedMs);
  const computeBackend = useEditorStore((s) => s.computePreference);

  const setExportSettings = useEditorStore((s) => s.setExportSettings);
  const setActive = useEditorStore((s) => s.setActive);
  const removePhoto = useEditorStore((s) => s.removePhoto);
  const undo = useEditorStore((s) => s.undo);
  const redo = useEditorStore((s) => s.redo);
  const copyParams = useEditorStore((s) => s.copyParams);
  const pasteParams = useEditorStore((s) => s.pasteParams);
  const resetAll = useEditorStore((s) => s.resetAll);

  useEffect(() => {
    void ProjectService.setUnsaved(unsaved).catch(() => {});
  }, [unsaved]);

  useEffect(() => {
    return useEditorStore.subscribe((state, previous) => {
      if (state.unsaved || state.loadSession.phase === "restoring") return;
      const dirtySettings =
        (state.exportDirty && !previous.exportDirty) ||
        (state.colorDirty && !previous.colorDirty);
      const changed =
        state.photos !== previous.photos ||
        state.params !== previous.params ||
        state.projectSourceHashes !== previous.projectSourceHashes ||
        state.projectFaceRecords !== previous.projectFaceRecords ||
        state.computePreference !== previous.computePreference ||
        state.rawByPhoto !== previous.rawByPhoto ||
        dirtySettings;
      if (changed) state.setUnsaved(true);
    });
  }, []);

  useEffect(() => {
    let unsubFace: (() => void) | undefined;
    let unsubBeauty: (() => void) | undefined;
    let unsubDrop: (() => void) | undefined;

    void AIService.subscribeFaceProgress((p) => {
      useEditorStore.getState().setFaceProgress(p);
    }).then((fn) => {
      unsubFace = fn;
    });

    void AIService.subscribeBeautyProgress((p) => {
      useEditorStore.getState().setBeautyProgress(p);
    }).then((fn) => {
      unsubBeauty = fn;
    });

    void ImageService.subscribeFileDrop({
      onEnter: () => setDragOver(true),
      onLeave: () => setDragOver(false),
      onDrop: async (paths) => {
        setDragOver(false);
        if (paths.length === 0) return;
        try {
          const loaded = await ImageService.importPaths(paths);
          if (loaded.length > 0) {
            useEditorStore.getState().addPhotos(loaded);
            useEditorStore.getState().notify("success", `已导入 ${loaded.length} 张照片`);
          }
        } catch (err) {
          useEditorStore.getState().notify("error", toUserError(err));
        }
      },
    }).then((fn) => {
      unsubDrop = fn;
    });

    return () => {
      unsubFace?.();
      unsubBeauty?.();
      unsubDrop?.();
    };
  }, []);

  const handleImport = useCallback(async () => {
    const state = useEditorStore.getState();
    if (state.importing) return;
    state.setImporting(true);
    try {
      const items = await ImageService.pickImages();
      if (items.length > 0) {
        useEditorStore.getState().addPhotos(items);
        useEditorStore.getState().notify("success", `已导入 ${items.length} 张照片`);
      }
    } catch (err) {
      useEditorStore.getState().notify("error", toUserError(err));
    } finally {
      useEditorStore.getState().setImporting(false);
    }
  }, []);

  const handleExport = useCallback(async () => {
    const state = useEditorStore.getState();
    const active = selectActivePhoto(state);
    if (!active || state.exporting) return;
    state.setExporting(true);
    try {
      const res = await ImageService.exportImage(
        active.path,
        selectActiveParams(state),
        state.exportSettings,
        undefined,
        state.rawByPhoto[active.id] ?? null,
      );
      useEditorStore
        .getState()
        .notify(
          "success",
          `已导出 ${baseName(res.path)} · ${formatFileSize(res.bytes)} · ${formatDuration(
            res.elapsedMs,
          )}`,
        );
    } catch (err) {
      const msg = toUserError(err);
      if (!isUserCancelled(msg)) {
        useEditorStore.getState().notify("error", msg);
      }
    } finally {
      useEditorStore.getState().setExporting(false);
    }
  }, []);

  const handleSaveProject = useCallback(async () => {
    const state = useEditorStore.getState();
    if (state.photos.length === 0) return;
    if (state.loadSession.phase !== "ready") {
      state.notify("info", "项目正在加载中，请稍候保存");
      return;
    }
    try {
      const canChangeSet = Boolean(state.projectPath && state.projectMeta.projectUuid);
      let saved;
      if (canChangeSet) {
        const changeset = buildChangeSet(state, newSaveRequestId());
        if (!changeset) {
          state.setUnsaved(false);
          state.notify("info", "没有需要保存的修改");
          return;
        }
        saved = await ProjectService.applyChangeset(state.projectPath!, changeset);
      } else {
        saved = await ProjectService.save(buildProjectDoc(state), state.projectPath ?? undefined);
      }
      useEditorStore.getState().setProjectPath(saved.path);
      useEditorStore.getState().setProjectSaved({
        projectUuid: saved.projectUuid,
        revision: saved.revision,
        createdAt: state.projectMeta.createdAt || new Date().toISOString(),
        updatedAt: new Date().toISOString(),
      });
      useEditorStore.getState().setPersistenceBaseline({
        ...buildProjectDoc(useEditorStore.getState()),
        projectUuid: saved.projectUuid,
        revision: saved.revision,
      });
      useEditorStore.getState().setUnsaved(false);
      useEditorStore.getState().notify("success", `项目已保存：${baseName(saved.path)}`);
    } catch (err) {
      const msg = toUserError(err);
      if (!isUserCancelled(msg)) {
        useEditorStore.getState().notify("error", msg);
      }
    }
  }, []);

  const handleOpenProject = useCallback(async () => {
    try {
      const opened = await ProjectService.open();
      if (!opened) return;
      const store = useEditorStore.getState();
      const projectId = await computeProjectId(opened.path, opened.project);
      const token = store.beginProjectLoad(projectId);
      const loadedPhotos = await ImageService.importPaths(
        opened.project.photos.map((p) => p.path),
      );
      const snapshot = buildProjectSnapshot(loadedPhotos, opened.project, projectId);
      store.commitProjectSnapshot(token, snapshot);
      store.notify("success", `已打开项目：${baseName(opened.path)}`);
    } catch (err) {
      const msg = toUserError(err);
      if (!isUserCancelled(msg)) {
        useEditorStore.getState().notify("error", msg);
      }
    }
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const shape = keyTargetShape(e.target);
      const meta = e.metaKey || e.ctrlKey;
      if (meta && e.key.toLowerCase() === "z") {
        e.preventDefault();
        if (e.shiftKey) redo();
        else undo();
        return;
      }
      if (meta && e.key.toLowerCase() === "s") {
        e.preventDefault();
        void handleSaveProject();
        return;
      }
      if (meta && e.key.toLowerCase() === "o") {
        e.preventDefault();
        void handleImport();
        return;
      }
      if (e.code === "Space" && spaceHoldsOriginal(shape, { mod: meta })) {
        e.preventDefault();
        useEditorStore.getState().setHoldOriginal(true);
      }
    };

    const onKeyUp = (e: KeyboardEvent) => {
      if (e.code === "Space") {
        useEditorStore.getState().setHoldOriginal(false);
      }
    };

    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
    };
  }, [handleImport, handleSaveProject, redo, undo]);

  const faceCountById: Record<string, number> = {};
  for (const [id, det] of Object.entries(facesById)) {
    faceCountById[id] = det?.faces.length ?? 0;
  }

  return (
    <div className={`lumi-studio ${platformClass()}`}>
      <TopBar
        mode={mode}
        onModeChange={setMode}
        hasPhoto={Boolean(photo)}
        photoCount={photos.length}
        unsaved={unsaved}
        canUndo={canUndo}
        canRedo={canRedo}
        canPaste={canPaste}
        importing={importing}
        exporting={exporting}
        exportSettings={exportSettings}
        onExportSettingsChange={(patch) =>
          setExportSettings({ ...exportSettings, ...patch })
        }
        onImport={() => void handleImport()}
        onOpenProject={() => void handleOpenProject()}
        onSaveProject={() => void handleSaveProject()}
        onUndo={undo}
        onRedo={redo}
        onCopyEdits={copyParams}
        onPasteEdits={pasteParams}
        onResetPhoto={resetAll}
        onExport={() => void handleExport()}
        onOpenBatch={() => setModal("batch")}
        onOpenRaw={() => setModal("raw")}
        onOpenModels={() => setModal("models")}
      />

      <div className="lumi-workspace">
        <Filmstrip
          photos={photos}
          activeId={activeId}
          paramsById={paramsById}
          faceCountById={faceCountById}
          onSelect={setActive}
          onRemove={removePhoto}
          onImport={() => void handleImport()}
        />

        <HeroCanvas
          photo={photo}
          effectUrl={effectUrl}
          dragOver={dragOver}
          onImport={() => void handleImport()}
          onOpenProject={() => void handleOpenProject()}
        />

        <aside className="lumi-inspector" aria-label="精修控制面板">
          <div className="lumi-inspector-scroll">
            {mode === "smart" ? (
              <SmartRetouchPanel
                photo={photo}
                onSwitchToPro={() => setMode("pro")}
              />
            ) : (
              <ProStudioPanel photo={photo} />
            )}
          </div>
        </aside>
      </div>

      <footer className="lumi-statusbar">
        <div className="lumi-statusbar-group">
          <span>
            {photo
              ? `${baseName(photo.path)} · ${photo.width} × ${photo.height}`
              : "LUMI RETOUCH 2.0 就绪"}
          </span>
        </div>
        <div className="lumi-statusbar-group tabular-nums">
          {renderElapsedMs !== null && renderElapsedMs > 0 ? (
            <span>渲染 {Math.round(renderElapsedMs)}ms</span>
          ) : null}
          <span>计算引擎：{computeBackend.toUpperCase()}</span>
        </div>
      </footer>

      <ToastHost items={notice ? [notice] : []} onDismiss={dismissNotice} />

      <Modal
        open={modal === "batch"}
        title="批量导出队列"
        maxWidth={820}
        onClose={() => setModal(null)}
      >
        <BatchWorkspace />
      </Modal>

      <Modal
        open={modal === "raw"}
        title="RAW 线性显影"
        maxWidth={560}
        onClose={() => setModal(null)}
      >
        <RawPanel />
      </Modal>

      <Modal
        open={modal === "models"}
        title="AI 模型与硬件加速"
        maxWidth={680}
        onClose={() => setModal(null)}
      >
        <ModelHubPanel />
      </Modal>
    </div>
  );
}
