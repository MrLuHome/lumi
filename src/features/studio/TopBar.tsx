import { useState } from "react";
import {
  Camera,
  ClipboardCopy,
  ClipboardPaste,
  Cpu,
  Download,
  FolderOpen,
  ImagePlus,
  Layers,
  Redo2,
  RotateCcw,
  Save,
  Sparkles,
  SlidersHorizontal,
  Undo2,
} from "lucide-react";
import { Button, SegmentedControl, Slider } from "../../design-system/primitives";
import type { ExportFormat, ExportSettings } from "../../types";

export type StudioMode = "smart" | "pro";

interface TopBarProps {
  mode: StudioMode;
  onModeChange: (mode: StudioMode) => void;
  hasPhoto: boolean;
  photoCount: number;
  unsaved: boolean;
  canUndo: boolean;
  canRedo: boolean;
  canPaste: boolean;
  importing: boolean;
  exporting: boolean;
  exportSettings: ExportSettings;
  onExportSettingsChange: (patch: Partial<ExportSettings>) => void;
  onImport: () => void;
  onOpenProject: () => void;
  onSaveProject: () => void;
  onUndo: () => void;
  onRedo: () => void;
  onCopyEdits: () => void;
  onPasteEdits: () => void;
  onResetPhoto: () => void;
  onExport: () => void;
  onOpenBatch: () => void;
  onOpenRaw: () => void;
  onOpenModels: () => void;
}

export function TopBar({
  mode,
  onModeChange,
  hasPhoto,
  photoCount,
  unsaved,
  canUndo,
  canRedo,
  canPaste,
  importing,
  exporting,
  exportSettings,
  onExportSettingsChange,
  onImport,
  onOpenProject,
  onSaveProject,
  onUndo,
  onRedo,
  onCopyEdits,
  onPasteEdits,
  onResetPhoto,
  onExport,
  onOpenBatch,
  onOpenRaw,
  onOpenModels,
}: TopBarProps) {
  const [exportOpen, setExportOpen] = useState(false);

  return (
    <header className="lumi-topbar" data-tauri-drag-region>
      {/* Left: Brand & Project / Import Actions */}
      <div className="lumi-topbar-left">
        <div className="lumi-brand" data-tauri-drag-region>
          <span className="lumi-brand-dot" aria-hidden="true" />
          <span>LUMI</span>
          <span className="lumi-brand-ver">2.0</span>
        </div>

        <span className="lumi-divider-v" aria-hidden="true" />

        <Button
          variant="ghost"
          size="sm"
          onClick={onImport}
          loading={importing}
          title="导入照片 (⌘O)"
        >
          <ImagePlus size={14} />
          <span>导入</span>
        </Button>

        <Button
          variant="ghost"
          size="icon"
          onClick={onOpenProject}
          title="打开项目 (.lumi)"
          aria-label="打开项目"
        >
          <FolderOpen size={14} />
        </Button>

        <Button
          variant="ghost"
          size="icon"
          onClick={onSaveProject}
          disabled={photoCount === 0}
          title="保存项目 (⌘S)"
          aria-label="保存项目"
        >
          <Save size={14} />
        </Button>

        {photoCount > 0 ? (
          <span className={`lumi-unsaved-pill ${unsaved ? "is-dirty" : ""}`}>
            {unsaved ? "未保存" : "已保存"}
          </span>
        ) : null}
      </div>

      {/* Center: Dual Studio Mode Switcher */}
      <div className="lumi-topbar-center">
        <SegmentedControl<StudioMode>
          ariaLabel="工作模式"
          value={mode}
          onChange={onModeChange}
          options={[
            { value: "smart", label: "智能精修", icon: <Sparkles size={13} /> },
            { value: "pro", label: "专业精修", icon: <SlidersHorizontal size={13} /> },
          ]}
        />
      </div>

      {/* Right: History, Utilities & Export */}
      <div className="lumi-topbar-right">
        <Button
          variant="ghost"
          size="icon"
          onClick={onUndo}
          disabled={!canUndo}
          title="撤销 (⌘Z)"
          aria-label="撤销"
        >
          <Undo2 size={14} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          onClick={onRedo}
          disabled={!canRedo}
          title="重做 (⌘⇧Z)"
          aria-label="重做"
        >
          <Redo2 size={14} />
        </Button>

        <span className="lumi-divider-v" aria-hidden="true" />

        <Button
          variant="ghost"
          size="icon"
          onClick={onCopyEdits}
          disabled={!hasPhoto}
          title="复制修图参数"
          aria-label="复制修图参数"
        >
          <ClipboardCopy size={14} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          onClick={onPasteEdits}
          disabled={!hasPhoto || !canPaste}
          title="粘贴修图参数"
          aria-label="粘贴修图参数"
        >
          <ClipboardPaste size={14} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          onClick={onResetPhoto}
          disabled={!hasPhoto}
          title="重置当前照片"
          aria-label="重置当前照片"
        >
          <RotateCcw size={14} />
        </Button>

        <span className="lumi-divider-v" aria-hidden="true" />

        <Button
          variant="ghost"
          size="icon"
          onClick={onOpenRaw}
          title="RAW 显影"
          aria-label="RAW 显影"
        >
          <Camera size={14} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          onClick={onOpenBatch}
          title="批量导出队列"
          aria-label="批量导出队列"
        >
          <Layers size={14} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          onClick={onOpenModels}
          title="AI 引擎与硬件"
          aria-label="AI 引擎与硬件"
        >
          <Cpu size={14} />
        </Button>

        <div className="lumi-popover-wrap">
          <Button
            variant="primary"
            size="sm"
            disabled={!hasPhoto}
            loading={exporting}
            onClick={() => setExportOpen((v) => !v)}
          >
            <Download size={13} />
            <span>{exporting ? "导出中…" : "导出成片"}</span>
          </Button>

          {exportOpen ? (
            <div className="lumi-popover" role="dialog" aria-label="导出设置">
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                <span style={{ fontSize: 12.5, fontWeight: 600 }}>导出设置</span>
                <span className="tabular-nums" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                  {exportSettings.format.toUpperCase()}
                </span>
              </div>

              <SegmentedControl<ExportFormat>
                fullWidth
                ariaLabel="导出格式"
                value={exportSettings.format}
                onChange={(format) => onExportSettingsChange({ format })}
                options={[
                  { value: "jpeg", label: "JPEG" },
                  { value: "png", label: "PNG" },
                  { value: "webp", label: "WebP" },
                ]}
              />

              {exportSettings.format !== "png" ? (
                <Slider
                  label="画质"
                  value={exportSettings.quality}
                  min={60}
                  max={100}
                  step={1}
                  defaultValue={92}
                  unit="%"
                  onChange={(quality) => onExportSettingsChange({ quality })}
                />
              ) : null}

              <Button
                variant="primary"
                size="md"
                loading={exporting}
                onClick={() => {
                  setExportOpen(false);
                  onExport();
                }}
              >
                <Download size={14} />
                <span>立即导出当前照片</span>
              </Button>
            </div>
          ) : null}
        </div>
      </div>
    </header>
  );
}
