import { ImagePlus, X } from "lucide-react";
import { Button } from "../../design-system/primitives";
import { isNeutral } from "../../state/params";
import type { EditParams, PhotoAsset } from "../../types";

interface FilmstripProps {
  photos: PhotoAsset[];
  activeId: string | null;
  paramsById: Record<string, EditParams>;
  faceCountById: Record<string, number>;
  onSelect: (id: string) => void;
  onRemove: (id: string) => void;
  onImport: () => void;
}

function baseName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

export function Filmstrip({
  photos,
  activeId,
  paramsById,
  faceCountById,
  onSelect,
  onRemove,
  onImport,
}: FilmstripProps) {
  return (
    <aside className="lumi-filmstrip" aria-label="照片胶片库">
      <div className="lumi-filmstrip-header">
        <span className="lumi-filmstrip-title">
          照片库 {photos.length > 0 ? `· ${photos.length}` : ""}
        </span>
        <Button variant="ghost" size="icon" onClick={onImport} title="导入更多照片">
          <ImagePlus size={14} />
        </Button>
      </div>

      <div className="lumi-filmstrip-list">
        {photos.length === 0 ? (
          <div
            style={{
              padding: "24px 10px",
              textAlign: "center",
              color: "var(--text-muted)",
              fontSize: 11.5,
              lineHeight: 1.5,
            }}
          >
            尚未导入照片
          </div>
        ) : (
          photos.map((item) => {
            const active = item.id === activeId;
            const params = paramsById[item.id];
            const edited = params ? !isNeutral(params) : false;
            const faces = faceCountById[item.id] ?? 0;

            return (
              <div
                key={item.id}
                role="button"
                tabIndex={0}
                className={`lumi-thumb-card ${active ? "is-active" : ""}`}
                onClick={() => onSelect(item.id)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    onSelect(item.id);
                  }
                }}
              >
                <div className="lumi-thumb-media">
                  <img
                    src={item.thumbUrl || item.previewUrl}
                    alt={baseName(item.path)}
                    loading="lazy"
                    draggable={false}
                  />
                  {faces > 0 ? (
                    <span className="lumi-thumb-badge">{faces} 人脸</span>
                  ) : null}
                  <button
                    type="button"
                    className="lumi-thumb-remove"
                    aria-label={`移除 ${baseName(item.path)}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      onRemove(item.id);
                    }}
                  >
                    <X size={11} />
                  </button>
                </div>

                <div className="lumi-thumb-meta">
                  <span className="lumi-thumb-name" title={baseName(item.path)}>
                    {baseName(item.path)}
                  </span>
                  {edited ? (
                    <span className="lumi-thumb-edited" title="已调整参数" />
                  ) : null}
                </div>
              </div>
            );
          })
        )}
      </div>
    </aside>
  );
}
