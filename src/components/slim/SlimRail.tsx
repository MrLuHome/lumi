import { Cloud, Eraser, Hand, History, Layers, Palette, ScanFace, SlidersHorizontal, Sparkles, Wand2 } from "lucide-react";
import type { SlimEntry } from "../../state/editorStore";
import type { Workspace } from "../../types";

interface SlimRailProps {
  entry: SlimEntry;
  workspace: Workspace;
  onEntry: (entry: SlimEntry) => void;
  onLegacyWorkspace: (workspace: Workspace) => void;
}

interface RailItem {
  key: string;
  label: string;
  icon: React.ReactNode;
  active: boolean;
  onSelect: () => void;
}

interface RailGroup {
  title: string;
  items: RailItem[];
}

/**
 * 左侧功能分组（任务书 §6）。
 *
 * 分组固定为：精修 / AI 修复 / 人像美化 / 光影与天空 / 色彩与滤镜 / 批量处理。
 * 每个条目都对应真实面板（不是占位按钮）；批量处理进入独立宽工作区。
 */
export function SlimRail({ entry, workspace, onEntry, onLegacyWorkspace }: SlimRailProps) {
  const isEdit = workspace === "edit";
  const groups: RailGroup[] = [
    {
      title: "精修",
      items: [
        {
          key: "oneclick",
          label: "一键精修",
          icon: <Sparkles size={14} />,
          active: isEdit && entry === "oneclick",
          onSelect: () => onEntry("oneclick"),
        },
        {
          key: "manual",
          label: "手动调整",
          icon: <Hand size={14} />,
          active: isEdit && entry === "manual",
          onSelect: () => onEntry("manual"),
        },
      ],
    },
    {
      title: "AI 修复",
      items: [
        {
          key: "repair",
          label: "AI 修复",
          icon: <Eraser size={14} />,
          active: isEdit && entry === "repair",
          onSelect: () => onEntry("repair"),
        },
      ],
    },
    {
      title: "人像美化",
      items: [
        {
          key: "beauty",
          label: "人像美化",
          icon: <Wand2 size={14} />,
          active: isEdit && entry === "beauty",
          onSelect: () => onEntry("beauty"),
        },
        {
          key: "subject",
          label: "主体选区",
          icon: <ScanFace size={14} />,
          active: isEdit && entry === "subject",
          onSelect: () => onEntry("subject"),
        },
      ],
    },
    {
      title: "光影与天空",
      items: [
        {
          key: "sky",
          label: "光影与天空",
          icon: <Cloud size={14} />,
          active: isEdit && entry === "sky",
          onSelect: () => onEntry("sky"),
        },
      ],
    },
    {
      title: "色彩与滤镜",
      items: [
        {
          key: "local",
          label: "局部调色",
          icon: <SlidersHorizontal size={14} />,
          active: isEdit && entry === "local",
          onSelect: () => onEntry("local"),
        },
        {
          key: "color",
          label: "智能调色",
          icon: <Palette size={14} />,
          active: isEdit && entry === "color",
          onSelect: () => onEntry("color"),
        },
        {
          key: "presets",
          label: "滤镜预设",
          icon: <Sparkles size={14} />,
          active: isEdit && entry === "presets",
          onSelect: () => onEntry("presets"),
        },
      ],
    },
    {
      title: "批量处理",
      items: [
        {
          key: "history",
          label: "历史记录",
          icon: <History size={14} />,
          active: isEdit && entry === "history",
          onSelect: () => onEntry("history"),
        },
        {
          key: "batch",
          label: "批量处理",
          icon: <Layers size={14} />,
          active: workspace === "batch",
          onSelect: () => onLegacyWorkspace("batch"),
        },
      ],
    },
  ];

  return (
    <nav className="slim-rail" aria-label="功能分组">
      {groups.map((group) => (
        <div key={group.title} className="slim-rail-group">
          <div className="slim-rail-title">{group.title}</div>
          {group.items.map((item) => (
            <button
              key={item.key}
              type="button"
              className={`slim-rail-btn ${item.active ? "is-active" : ""}`}
              aria-pressed={item.active}
              onClick={item.onSelect}
            >
              {item.icon}
              <span>{item.label}</span>
            </button>
          ))}
        </div>
      ))}
    </nav>
  );
}
