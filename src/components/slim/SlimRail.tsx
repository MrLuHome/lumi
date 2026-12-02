import { Hand, Layers, Sparkles } from "lucide-react";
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
 * 左侧功能分组（核心引擎优先版）。
 *
 * 普通界面只保留两个入口：
 * - 一键精修：整图自动分析 + 统一强度；
 * - 手动调整：磨皮、瘦脸、瘦身、基础曝光与色彩（都在同一个面板里，逐项展开）。
 *
 * 其余功能（AI 修复 / 换天空 / 局部调色 / 智能调色 / 滤镜预设 / 主体选区 /
 * 历史面板）代码暂时保留，但不出现在普通界面；批量处理放在「文件」菜单。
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
      title: "基础能力",
      items: [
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
