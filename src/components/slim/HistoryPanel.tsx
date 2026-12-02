import { History, Redo2, Undo2 } from "lucide-react";
import {
  selectCanRedo,
  selectCanUndo,
  useEditorStore,
} from "../../state/editorStore";
import type { PhotoAsset } from "../../types";

function formatTime(at: number): string {
  const date = new Date(at);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

/**
 * 历史记录面板：把撤销/重做栈显示成可点击的步骤列表。
 *
 * 这里的每一步都是「参数快照」（与快捷键撤销同一份数据），
 * 点任意一步会跳回该参数状态，同时保留可重做的未来步骤。
 */
export function HistoryPanel({ photo }: { photo: PhotoAsset | null }) {
  const photoId = photo?.id ?? null;
  const stack = useEditorStore((state) =>
    state.activeId ? state.history[state.activeId] : undefined,
  );
  const canUndo = useEditorStore(selectCanUndo);
  const canRedo = useEditorStore(selectCanRedo);
  const undo = useEditorStore((state) => state.undo);
  const redo = useEditorStore((state) => state.redo);
  const jumpHistory = useEditorStore((state) => state.jumpHistory);

  const entries = stack?.past ?? [];
  const futureCount = stack?.future.length ?? 0;

  return (
    <aside className="slim-panel history-panel" aria-label="历史记录">
      <header className="slim-panel-head">
        <h2 className="slim-title">历史记录</h2>
        <p className="slim-subtitle">
          每次修改都会留下一步记录；点击任意一步可跳回该状态，跳回后仍能继续重做。
        </p>
      </header>

      <div className="history-actions">
        <button
          type="button"
          className="btn"
          disabled={!canUndo}
          onClick={() => undo()}
          title="撤销上一步（Ctrl/Cmd+Z）"
        >
          <Undo2 size={13} /> 撤销
        </button>
        <button
          type="button"
          className="btn"
          disabled={!canRedo}
          onClick={() => redo()}
          title="重做（Ctrl/Cmd+Shift+Z）"
        >
          <Redo2 size={13} /> 重做
        </button>
        <span className="history-count">
          {entries.length} 步可回退{futureCount > 0 ? ` · ${futureCount} 步可重做` : ""}
        </span>
      </div>

      <ol className="history-list">
        <li className="history-current">
          <History size={13} />
          <span className="history-entry-label">当前状态</span>
          {futureCount > 0 ? (
            <span className="history-entry-time">（{futureCount} 步可重做）</span>
          ) : null}
        </li>
        {entries
          .map((entry, index) => ({ entry, index }))
          .reverse()
          .map(({ entry, index }) => (
            <li key={`${entry.at}-${index}`} className="history-entry">
              <button
                type="button"
                onClick={() => {
                  if (photoId) jumpHistory(photoId, index);
                }}
                title={`跳回这一步之前（会撤销之后的 ${entries.length - index} 步）`}
              >
                <span className="history-entry-label">{entry.label}</span>
                <span className="history-entry-time">{formatTime(entry.at)}</span>
              </button>
            </li>
          ))}
      </ol>

      {entries.length === 0 ? (
        <p className="slim-empty">
          还没有可回退的修改。调整任意参数后，这里会出现每一步记录。
        </p>
      ) : null}
    </aside>
  );
}
