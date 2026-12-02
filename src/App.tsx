import { useCallback, useEffect } from "react";
import type { ReactNode } from "react";
import { ArrowLeft } from "lucide-react";
import { TopBar } from "./components/TopBar";
import { LibraryRail } from "./components/LibraryRail";
import { CanvasStage } from "./components/CanvasStage";
import { SmartPanel } from "./components/SmartPanel";
import { PresetPanel } from "./components/PresetPanel";
import { BatchWorkspace } from "./components/BatchWorkspace";
import { SlimRail } from "./components/slim/SlimRail";
import { RawPanel } from "./components/RawPanel";
import { ColorPanel } from "./components/ColorPanel";
import { PerformancePanel } from "./components/PerformancePanel";
import { AiPortraitPanel } from "./components/AiPortraitPanel";
import { ModelHubPanel } from "./components/ModelHubPanel";
import { OneClickPanel } from "./components/slim/OneClickPanel";
import { ManualPanel } from "./components/slim/ManualPanel";
import { RepairPanel } from "./components/slim/RepairPanel";
import { BeautyPolishPanel } from "./components/slim/BeautyPolishPanel";
import { SkyPanel } from "./components/slim/SkyPanel";
import { SubjectMaskPanel } from "./components/SubjectMaskPanel";
import { LocalAdjustPanel } from "./components/slim/LocalAdjustPanel";
import { SmartColorPanel } from "./components/slim/SmartColorPanel";
import { HistoryPanel } from "./components/slim/HistoryPanel";
import { StatusBar } from "./components/StatusBar";
import { Toast } from "./components/ui/Toast";
import { LEGACY_PANELS_ENABLED } from "./components/slim/featureFlags";
import { usePreviewRenderer } from "./hooks/usePreviewRenderer";
import {
  detectFaces,
  exportImage,
  importPaths,
  openProject,
  pickImages,
  restoreFaces,
  applyProjectChangeset,
  saveProject,
  setUnsavedChanges,
  subscribeBeautyProgress,
  subscribeFaceProgress,
  subscribeToFileDrop,
} from "./lib/backend";
import { formatDuration, formatFileSize } from "./lib/format";
import { platformClass } from "./lib/platform";
import { devLog, safeName } from "./lib/diagnostics";
import { keyTargetShape, spaceHoldsOriginal } from "./lib/shortcuts";
import {
  selectActiveParams,
  selectActivePhoto,
  selectCanRedo,
  selectCanUndo,
  selectEffectUrl,
  useEditorStore,
} from "./state/editorStore";
import { buildChangeSet, buildProjectDoc, buildProjectSnapshot, computeProjectId } from "./state/project";

function toMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string") return error;
  // ChangeSet 失败响应是 { kind, message, currentRevision }。
  if (error && typeof error === "object" && typeof (error as { message?: unknown }).message === "string") {
    return (error as { message: string }).message;
  }
  return "操作失败，请重试";
}

/** 保存幂等键：优先使用 crypto.randomUUID，旧 WebView 回退到时间+随机数。 */
function newSaveRequestId(): string {
  const cryptoApi = globalThis.crypto;
  if (cryptoApi && typeof cryptoApi.randomUUID === "function") {
    return cryptoApi.randomUUID();
  }
  return `save-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

function isCancelled(message: string): boolean {
  return message.includes("取消");
}

function baseName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

/**
 * 旧面板的临时宿主：能力保留、入口收进「文件」菜单，并给一条明确的返回路径。
 * 这样老用户找得到批量/RAW，普通用户看不到。
 */
function LegacyHost({
  label,
  wide = false,
  onBack,
  children,
}: {
  label: string;
  wide?: boolean;
  onBack: () => void;
  children: ReactNode;
}) {
  return (
    <section className={`legacy-host ${wide ? "is-wide" : "is-column"}`}>
      <header className="legacy-bar">
        <button type="button" className="btn" onClick={onBack}>
          <ArrowLeft size={13} />
          返回修图
        </button>
        <span className="legacy-label">{label}已移到「文件」菜单，这里只是临时打开</span>
      </header>
      <div className="legacy-body">{children}</div>
    </section>
  );
}

export default function App() {
  usePreviewRenderer();

  const photos = useEditorStore((state) => state.photos);
  const activeId = useEditorStore((state) => state.activeId);
  const photo = useEditorStore(selectActivePhoto);
  const slimEntry = useEditorStore((state) => state.slimEntry);
  const setSlimEntry = useEditorStore((state) => state.setSlimEntry);
  const effectUrl = useEditorStore(selectEffectUrl);
  const canUndo = useEditorStore(selectCanUndo);
  const canRedo = useEditorStore(selectCanRedo);
  const canPaste = useEditorStore((state) => Boolean(state.clipboard));
  const compareMode = useEditorStore((state) => state.compareMode);
  const importing = useEditorStore((state) => state.importing);
  const exporting = useEditorStore((state) => state.exporting);
  const projectPath = useEditorStore((state) => state.projectPath);
  const unsaved = useEditorStore((state) => state.unsaved);
  const workspace = useEditorStore((state) => state.workspace);
  const setWorkspace = useEditorStore((state) => state.setWorkspace);

  // 界面精简后老用户的批量/RAW 入口换了位置，首次进入提示一次。
  useEffect(() => {
    const key = "lumi.slim.legacy-hint.v1";
    try {
      if (window.localStorage.getItem(key)) return;
      window.localStorage.setItem(key, "1");
    } catch {
      // 隐私模式禁用存储时直接提示，不影响使用。
    }
    useEditorStore.getState().notify("info", "批量处理和 RAW 已移到「文件」菜单");
  }, []);

  // 有未保存修改时同步给 Rust：关闭窗口/⌘Q 前弹出原生确认，避免静默丢失。
  useEffect(() => {
    void setUnsavedChanges(unsaved).catch(() => {});
  }, [unsaved]);

  // 只比较会被写入项目的引用；恢复期由 commitProjectSnapshot 自己清零。
  useEffect(() => {
    return useEditorStore.subscribe((state, previous) => {
      if (state.unsaved || state.loadSession.phase === "restoring") return;
      // 切照片会把该照片自己的色彩/导出设置同步到界面（见 setActive），
      // 那是「显示」，不是编辑：只看 dirty 标记的翻转，不看对象引用变化。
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

  const handleImport = useCallback(async () => {
    const state = useEditorStore.getState();
    if (state.importing) return;
    state.setImporting(true);
    try {
      const items = await pickImages();
      if (items.length > 0) {
        useEditorStore.getState().addPhotos(items);
        useEditorStore.getState().notify("success", `已导入 ${items.length} 张照片`);
      }
    } catch (error) {
      useEditorStore.getState().notify("error", toMessage(error));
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
      const result = await exportImage(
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
          `已导出 ${baseName(result.path)} · ${formatFileSize(result.bytes)} · ${formatDuration(
            result.elapsedMs,
          )}`,
        );
      // 导出是最终产物：若结构扫描发现接缝/块状/过度抹平，必须让用户看到，
      // 不能只在预览警告里出现。这里不阻断导出，也不假装「无问题」。
      if (result.warnings.length > 0) {
        const shown = result.warnings.slice(0, 2).join("；");
        const rest = result.warnings.length > 2 ? `（另有 ${result.warnings.length - 2} 条提示）` : "";
        useEditorStore
          .getState()
          .notify("info", `导出完成，但检测到结构提示：${shown}${rest}。请放大检查。`);
      }
    } catch (error) {
      const message = toMessage(error);
      // 用户在保存对话框点取消，不弹错误。
      if (!isCancelled(message)) useEditorStore.getState().notify("error", message);
    } finally {
      useEditorStore.getState().setExporting(false);
    }
  }, []);

  const handleSaveProject = useCallback(async () => {
    const state = useEditorStore.getState();
    if (state.photos.length === 0) return;
    if (state.loadSession.phase !== "ready") {
      state.notify("info", "项目正在加载或恢复，暂不能保存");
      return;
    }
    const started = performance.now();
    devLog("save_started", { projectId: state.loadSession.projectId, photos: state.photos.length });
    try {
      const canUseChangeSet = Boolean(state.projectPath && state.projectMeta.projectUuid);
      let saved;
      if (canUseChangeSet) {
        // 已有项目：只提交本次真正修改的字段，后端校验身份与 revision。
        const changeset = buildChangeSet(state, newSaveRequestId());
        if (!changeset) {
          useEditorStore.getState().setUnsaved(false);
          useEditorStore.getState().notify("info", "没有需要保存的修改");
          return;
        }
        saved = await applyProjectChangeset(state.projectPath!, changeset);
        devLog("changeset_saved", {
          operations: changeset.operations.length,
          revision: saved.revision,
          duplicate: Boolean(saved.duplicate),
        });
      } else {
        // 新项目首次保存：需要创建文件，仍使用整包写入。
        const doc = buildProjectDoc(state);
        saved = await saveProject(doc, state.projectPath ?? undefined);
      }
      useEditorStore.getState().setProjectPath(saved.path);
      // 回写项目身份与保存代数：防止下一次保存用旧快照覆盖更新的磁盘内容。
      useEditorStore.getState().setProjectSaved({
        projectUuid: saved.projectUuid,
        revision: saved.revision,
        createdAt: state.projectMeta.createdAt || new Date().toISOString(),
        updatedAt: new Date().toISOString(),
      });
      // 关键：无论整包还是增量，保存成功后都要把**本次写盘结果**当成新基线。
      // 否则 rawDoc 停留在上一次保存的内容：
      // - 改完再改回去会被判成「没有需要保存的修改」，磁盘留着旧值；
      // - 新增过的照片下次保存会重复 addPhoto 被后端拒绝。
      useEditorStore.getState().setPersistenceBaseline({
        ...buildProjectDoc(useEditorStore.getState()),
        projectUuid: saved.projectUuid,
        revision: saved.revision,
        createdAt: state.projectMeta.createdAt || new Date().toISOString(),
        updatedAt: new Date().toISOString(),
      });
      useEditorStore.getState().setUnsaved(false);
      devLog("save_completed", {
        projectId: state.loadSession.projectId,
        bytes: saved.bytes,
        elapsedMs: Math.round(performance.now() - started),
      });
      useEditorStore
        .getState()
        .notify(
          "success",
          saved.duplicate
            ? `项目已保存（该次保存此前已完成）：${baseName(saved.path)}`
            : `项目已保存：${baseName(saved.path)} · ${formatFileSize(saved.bytes)}`,
        );
    } catch (error) {
      const message = toMessage(error);
      if (!isCancelled(message)) useEditorStore.getState().notify("error", message);
    }
  }, []);

  const handleOpenProject = useCallback(async () => {
    const started = performance.now();
    // 失败时必须把加载状态机退出 loading，否则 editable() 永远为 false，
    // 用户之后的每一次调整/保存都会被静默忽略（看起来像「界面死了」）。
    let requestId = 0;
    try {
      const opened = await openProject();
      requestId = useEditorStore.getState().beginProjectLoad(opened.path);
      devLog("load_started", {
        requestId,
        project: safeName(opened.path),
        photos: opened.project.photos.length,
      });

      const items = await importPaths(opened.project.photos.map((entry) => entry.path));
      if (useEditorStore.getState().loadSession.requestId !== requestId) return;
      devLog("database_loaded", {
        requestId,
        restoredItems: items.length,
        elapsedMs: Math.round(performance.now() - started),
      });
      if (items.length === 0) {
        useEditorStore
          .getState()
          .abortProjectLoad(requestId, "photos-unavailable", "项目中的照片文件都不存在");
        useEditorStore.getState().notify("error", "项目中的照片文件都不存在，无法恢复");
        return;
      }

      const projectId = await computeProjectId(opened.path, opened.project);
      const snapshot = buildProjectSnapshot(items, opened.project, projectId);
      const committed = useEditorStore.getState().commitProjectSnapshot(requestId, snapshot);
      if (!committed) {
        if (snapshot.fatal) useEditorStore.getState().notify("error", snapshot.fatal);
        devLog("load_failed", { requestId, code: "project-invalid" });
        // 项目结构损坏：保留原来能用的编辑状态，不要把界面钉在 failed 上。
        useEditorStore
          .getState()
          .abortProjectLoad(requestId, "project-invalid", snapshot.fatal ?? "项目结构损坏");
        return;
      }
      useEditorStore.getState().setProjectPath(opened.path);
      const missing = snapshot.missing.length;
      useEditorStore.getState().notify(
        missing > 0 ? "info" : "success",
        missing > 0
          ? `已恢复项目（${items.length}/${opened.project.photos.length} 张照片，${missing} 张文件缺失）`
          : `已打开项目：${baseName(opened.path)}`,
      );
      if (snapshot.warnings.length > 0) {
        devLog("load_warnings", { requestId, count: snapshot.warnings.length });
      }
      if (opened.migrationLog && opened.migrationLog.length > 0) {
        // 迁移日志来自后端（同时写入 ~/Library/Logs/LumiRetouch/migration.log）。
        devLog("project_migrated", { requestId, lines: opened.migrationLog.length });
        useEditorStore.getState().notify("info", opened.migrationLog.join("；"));
      }

      // 恢复到 ready 之前只更新检测结果与参数快照，不允许默认参数写回。
      useEditorStore.getState().beginFaceRestore(requestId);
      let pending = 0;
      let missingFaces = 0;
      let changed = 0;
      let discarded = 0;
      for (const item of items) {
        if (useEditorStore.getState().loadSession.requestId !== requestId) return;
        const records = useEditorStore.getState().projectFaceRecords[item.id] ?? [];
        if (records.length === 0) continue;
        try {
          const detection = await detectFaces(item.path);
          if (useEditorStore.getState().loadSession.requestId !== requestId) return;
          useEditorStore.getState().setDetectedFaces(item.id, detection, requestId);
          const restored = await restoreFaces(
            item.path,
            records,
            useEditorStore.getState().projectSourceHashes[item.id],
          );
          if (useEditorStore.getState().loadSession.requestId !== requestId) return;
          useEditorStore.getState().applyFaceRestore(item.id, restored, requestId);
          pending += restored.pending.length;
          missingFaces += restored.missing.length;
          discarded += restored.discardedDense;
          if (restored.sourceChanged) changed += 1;
        } catch (error) {
          devLog("face_restore_failed", { requestId, photo: safeName(item.path), error: toMessage(error) });
        }
      }
      if (useEditorStore.getState().loadSession.requestId !== requestId) return;
      useEditorStore.getState().finishProjectLoad(requestId);
      devLog("ui_ready", { requestId, elapsedMs: Math.round(performance.now() - started) });

      if (changed > 0) {
        useEditorStore
          .getState()
          .notify("info", `${changed} 张照片的原图文件已变化，人脸参数需人工确认`);
      } else if (discarded > 0) {
        useEditorStore
          .getState()
          .notify("info", `${discarded} 张旧照片的人脸分析结果来自不同版本，已作废，请重新精修`);
      } else if (pending > 0) {
        useEditorStore
          .getState()
          .notify("info", `${pending} 张照片的人脸需要重新确认，建议重新精修一次`);
      } else if (missingFaces > 0) {
        useEditorStore
          .getState()
          .notify("info", `${missingFaces} 张人脸的编辑记录已保留（本次未检测到）`);
      }
    } catch (error) {
      const message = toMessage(error);
      // 诊断日志不写完整错误文本：解码错误里可能带绝对路径。
      devLog("load_failed", { code: "load_error", errorLength: message.length });
      // 加载没走完成功路径：把状态机从 loading/restoring 里放出来。
      // 用户点了取消（系统对话框）不算失败，也不该锁死界面。
      const state = useEditorStore.getState();
      if (
        requestId > 0 &&
        state.loadSession.requestId === requestId &&
        state.loadSession.phase !== "ready"
      ) {
        // 不调用 failProjectLoad：那会把 phase 钉在 failed，
        // editable() 只认 ready，用户既不能编辑也不能保存（界面像死了）。
        state.abortProjectLoad(requestId, isCancelled(message) ? "load-cancelled" : "load-error", message);
      }
      if (!isCancelled(message)) useEditorStore.getState().notify("error", message);
    }
  }, []);

  const handleUndo = useCallback(() => useEditorStore.getState().undo(), []);
  const handleRedo = useCallback(() => useEditorStore.getState().redo(), []);
  const handleToggleCompare = useCallback(() => useEditorStore.getState().toggleCompare(), []);
  const handleResetAll = useCallback(() => useEditorStore.getState().resetAll(), []);
  const handleFit = useCallback(() => useEditorStore.getState().fitToWindow(), []);
  const handleActualPixels = useCallback(() => useEditorStore.getState().actualPixels(), []);
  const handleZoom200 = useCallback(() => {
    const state = useEditorStore.getState();
    state.setZoom(2);
  }, []);
  const handleCopyParams = useCallback(() => useEditorStore.getState().copyParams(), []);
  const handlePasteParams = useCallback(() => useEditorStore.getState().pasteParams(), []);

  // 桌面端文件拖拽导入
  useEffect(() => {
    let alive = true;
    let unsubscribe: (() => void) | undefined;
    void subscribeToFileDrop({
      onEnter: () => useEditorStore.getState().setDragActive(true),
      onLeave: () => useEditorStore.getState().setDragActive(false),
      onDrop: async (paths) => {
        const state = useEditorStore.getState();
        state.setDragActive(false);
        try {
          const items = await importPaths(paths);
          if (items.length === 0) {
            state.notify("error", "没有找到可导入的图片（支持 JPG / PNG / WebP / TIFF）");
            return;
          }
          useEditorStore.getState().addPhotos(items);
          useEditorStore.getState().notify("success", `已导入 ${items.length} 张照片`);
        } catch (error) {
          useEditorStore.getState().notify("error", toMessage(error));
        }
      },
    }).then((cleanup) => {
      if (alive) unsubscribe = cleanup;
      else cleanup();
    });
    return () => {
      alive = false;
      unsubscribe?.();
    };
  }, []);

  // 人脸检测进度（真实后端事件）。
  useEffect(() => {
    let alive = true;
    let unsubscribe: (() => void) | undefined;
    subscribeFaceProgress((progress) => {
      useEditorStore.getState().setFaceProgress(progress);
    }).then((cleanup) => {
      if (alive) unsubscribe = cleanup;
      else cleanup();
    });
    return () => {
      alive = false;
      unsubscribe?.();
    };
  }, []);

  // AI 美肤分析进度（检测 → 蒙版 → 指标）。
  useEffect(() => {
    let alive = true;
    let unsubscribe: (() => void) | undefined;
    subscribeBeautyProgress((progress) => {
      useEditorStore.getState().setBeautyProgress(progress);
    }).then((cleanup) => {
      if (alive) unsubscribe = cleanup;
      else cleanup();
    });
    return () => {
      alive = false;
      unsubscribe?.();
    };
  }, []);

  // 全局快捷键
  useEffect(() => {
    const isTyping = (target: EventTarget | null) => {
      const shape = keyTargetShape(target);
      return shape.tagName === "INPUT" || shape.tagName === "TEXTAREA" || Boolean(shape.contentEditable);
    };

    const onKeyDown = (event: KeyboardEvent) => {
      const state = useEditorStore.getState();
      const mod = event.metaKey || event.ctrlKey;
      const key = event.key.toLowerCase();
      const typing = isTyping(event.target);

      // 输入框里的撤销/重做属于输入框自己，不能被劫持成撤销照片参数。
      if (mod && key === "z" && !typing) {
        event.preventDefault();
        if (event.shiftKey) state.redo();
        else state.undo();
        return;
      }
      if (mod && key === "s") {
        event.preventDefault();
        void handleSaveProject();
        return;
      }
      if (mod && event.altKey && key === "c") {
        event.preventDefault();
        state.copyParams();
        return;
      }
      if (mod && event.altKey && key === "v") {
        event.preventDefault();
        state.pasteParams();
        return;
      }
      if (mod && key === "o") {
        event.preventDefault();
        if (event.shiftKey) void handleOpenProject();
        else void handleImport();
        return;
      }
      if (mod && key === "e") {
        event.preventDefault();
        void handleExport();
        return;
      }
      // 菜单与工具栏标注的「对比 ⌘\」必须真的可用（循环：分屏 → 差异 → 关闭）。
      if (mod && event.key === "\\") {
        event.preventDefault();
        state.toggleCompare();
        return;
      }
      if (typing) return;

      switch (event.key) {
        case " ":
          // 空格：按住看原图。带修饰键、或在输入框/按钮上时不抢。
          if (!spaceHoldsOriginal(keyTargetShape(event.target), { mod })) break;
          // 否则空格默认会滚动页面；这里改成「按住看原图」。
          event.preventDefault();
          state.setHoldOriginal(true);
          break;
        case "f":
        case "0":
          state.fitToWindow();
          break;
        case "1":
          state.actualPixels();
          break;
        case "2":
          state.setZoom(2);
          break;
        case "=":
        case "+":
          state.zoomStep(1);
          break;
        case "-":
          state.zoomStep(-1);
          break;
        case "Escape":
          state.setCompareMode("off");
          break;
        default:
          break;
      }
    };

    const onKeyUp = (event: KeyboardEvent) => {
      if (event.key === " ") useEditorStore.getState().setHoldOriginal(false);
    };
    const onBlur = () => useEditorStore.getState().setHoldOriginal(false);

    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("blur", onBlur);
    };
  }, [handleImport, handleExport, handleSaveProject, handleOpenProject]);

  // 开关只在需要整体回滚时关掉：旧面板不再渲染，右栏始终回到双入口。
  const showLegacy = LEGACY_PANELS_ENABLED && workspace !== "edit";

  return (
    <div className={`app ${platformClass()}`}>
      <TopBar
        photo={photo}
        canUndo={canUndo}
        canRedo={canRedo}
        canPaste={canPaste}
        compareMode={compareMode}
        onLegacyWorkspace={setWorkspace}
        importing={importing}
        exporting={exporting}
        onImport={handleImport}
        onExport={handleExport}
        onSaveProject={handleSaveProject}
        onOpenProject={handleOpenProject}
        onUndo={handleUndo}
        onRedo={handleRedo}
        onCopyParams={handleCopyParams}
        onPasteParams={handlePasteParams}
        onToggleCompare={handleToggleCompare}
        onResetAll={handleResetAll}
        onFit={handleFit}
        onActualPixels={handleActualPixels}
        onZoom200={handleZoom200}
      />

      <div className="workspace">
        <SlimRail
          entry={slimEntry}
          workspace={workspace}
          onEntry={setSlimEntry}
          onLegacyWorkspace={setWorkspace}
        />
        {showLegacy && workspace === "batch" ? (
          <LegacyHost label="批量处理" wide onBack={() => setSlimEntry(slimEntry)}>
            <BatchWorkspace />
          </LegacyHost>
        ) : (
          <>
            <LibraryRail photos={photos} activeId={activeId} onImport={handleImport} />
            <CanvasStage photo={photo} effectUrl={effectUrl} onImport={handleImport} />
            {!showLegacy ? (
              slimEntry === "oneclick" ? (
                <OneClickPanel photo={photo} />
              ) : slimEntry === "repair" ? (
                <RepairPanel photo={photo} />
              ) : slimEntry === "beauty" ? (
                <BeautyPolishPanel photo={photo} />
              ) : slimEntry === "subject" ? (
                <SubjectMaskPanel photo={photo} />
              ) : slimEntry === "sky" ? (
                <SkyPanel photo={photo} />
              ) : slimEntry === "local" ? (
                <LocalAdjustPanel photo={photo} />
              ) : slimEntry === "color" ? (
                <SmartColorPanel photo={photo} />
              ) : slimEntry === "history" ? (
                <HistoryPanel photo={photo} />
              ) : slimEntry === "presets" ? (
                <PresetPanel />
              ) : (
                <ManualPanel photo={photo} />
              )
            ) : (
              <LegacyHost
                label={workspace === "raw" ? "RAW 显影" : "这个功能"}
                onBack={() => setSlimEntry(slimEntry)}
              >
                {/* 旧面板代码全部保留，只是从主入口隐藏（见 featureFlags）。 */}
                {workspace === "smart" ? (
                  <SmartPanel />
                ) : workspace === "presets" ? (
                  <PresetPanel />
                ) : workspace === "raw" ? (
                  <RawPanel />
                ) : workspace === "color" ? (
                  <ColorPanel />
                ) : workspace === "performance" ? (
                  <PerformancePanel />
                ) : workspace === "ai" ? (
                  <AiPortraitPanel photo={photo} />
                ) : workspace === "models" ? (
                  <ModelHubPanel />
                ) : null}
              </LegacyHost>
            )}
          </>
        )}
      </div>

      <StatusBar photo={photo} />
      <Toast />
      {projectPath || unsaved ? (
        <span
          className={`project-indicator${unsaved ? " unsaved" : ""}`}
          title={projectPath ?? "尚未保存到磁盘"}
        >
          {projectPath ? `项目：${baseName(projectPath)}` : "未命名项目"}
          {unsaved ? " · 未保存" : ""}
        </span>
      ) : null}
    </div>
  );
}
