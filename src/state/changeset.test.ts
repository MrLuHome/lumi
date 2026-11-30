import { describe, expect, it } from "vitest";
import { createEditorStore } from "./editorStore";
import {
  buildChangeSet,
  buildFieldPatch,
  buildProjectDoc,
  buildProjectSnapshot,
} from "./project";
import { defaultParams } from "./params";
import type { PhotoAsset, ProjectDoc, ProjectPhoto } from "../types";

function makePhoto(id: string, path: string): PhotoAsset {
  return {
    id,
    path,
    fileName: path.split("/").pop() ?? path,
    format: "JPEG",
    bitDepth: 8,
    width: 4000,
    height: 3000,
    fileSize: 4_200_000,
    hasAlpha: false,
    thumbUrl: "data:image/jpeg;base64,thumb",
    previewUrl: "data:image/jpeg;base64,preview",
    previewWidth: 1800,
    previewHeight: 1350,
  };
}

function basePhoto(path: string): ProjectPhoto {
  return {
    path,
    params: defaultParams(),
    masks: [],
    export: {
      format: "jpeg",
      quality: 92,
      resize: null,
      filenameTemplate: "",
      watermark: null,
    } as never,
    sourceHash: "hash",
    faces: [],
    subjects: [],
    maskMeta: null,
    source: { sourceType: "raster", path, hash: "hash", metadata: { camera: "X" } },
    raw: null,
    color: null,
    futurePhotoField: { keep: true },
  } as ProjectPhoto;
}

function baseDoc(): ProjectDoc {
  return {
    version: 3,
    createdAt: "2026-01-01T00:00:00.000Z",
    activeIndex: 0,
    export: {
      format: "jpeg",
      quality: 92,
      resize: null,
      filenameTemplate: "",
      watermark: null,
    } as never,
    photos: [basePhoto("/photos/a.jpg")],
    projectUuid: "project-uuid-1",
    revision: 7,
    updatedAt: "2026-01-01T00:00:00.000Z",
  };
}

function openStore() {  const store = createEditorStore();
  const assets = [makePhoto("photo-a", "/photos/a.jpg")];
  const requestId = store.getState().beginProjectLoad("/tmp/a.lumi");
  const snapshot = buildProjectSnapshot(assets, baseDoc(), "project-1");
  expect(store.getState().commitProjectSnapshot(requestId, snapshot)).toBe(true);
  store.getState().finishProjectLoad(requestId);
  return store;
}

describe("ROUND 10 ChangeSet 构造", () => {
  it("只输出发生变化的字段", () => {
    const store = openStore();
    store.getState().updateParam("exposure", 12);

    const changeset = buildChangeSet(store.getState(), "req-1");
    expect(changeset).not.toBeNull();
    expect(changeset!.projectId).toBe("project-uuid-1");
    expect(changeset!.baseRevision).toBe(7);
    expect(changeset!.requestId).toBe("req-1");
    expect(changeset!.rebaseOnConflict).toBe(true);
    const params = changeset!.operations.filter((op) => op.type === "updatePhotoParams");
    expect(params).toHaveLength(1);
    expect(params[0]).toMatchObject({
      type: "updatePhotoParams",
      photo: "/photos/a.jpg",
      patch: { exposure: 12 },
    });
    // 未修改字段不应出现在补丁里。
    expect(params[0]).not.toMatchObject({ patch: { contrast: expect.anything() } });
  });

  it("没有修改时不生成 ChangeSet", () => {
    const store = openStore();
    expect(buildChangeSet(store.getState(), "req-2")).toBeNull();
  });

  it("把改动改回原值后不再提交该字段（基线必须是保存后的磁盘内容）", () => {
    const store = openStore();
    store.getState().updateParam("exposure", 12);
    // 模拟一次成功保存：App 会把写盘结果回写为基线。
    const saved = buildProjectDoc(store.getState());
    store.getState().setPersistenceBaseline({
      ...saved,
      projectUuid: "project-uuid-1",
      revision: 8,
    });

    // 改回原值：磁盘（基线）现在是 12，所以 12 → 0 是一次真实修改。
    store.getState().updateParam("exposure", 0);
    const changeset = buildChangeSet(store.getState(), "req-3");
    expect(changeset).not.toBeNull();
    const params = changeset!.operations.filter((op) => op.type === "updatePhotoParams");
    expect(params[0]).toMatchObject({ patch: { exposure: 0 } });

    // 再改回 12 并再次保存后，不该再有任何增量。
    store.getState().updateParam("exposure", 12);
    store.getState().setPersistenceBaseline({
      ...buildProjectDoc(store.getState()),
      projectUuid: "project-uuid-1",
      revision: 9,
    });
    expect(buildChangeSet(store.getState(), "req-4")).toBeNull();
  });

  it("图库里移除的照片会生成显式 removePhoto", () => {
    const store = createEditorStore();
    const assets = [makePhoto("photo-a", "/photos/a.jpg"), makePhoto("photo-b", "/photos/b.jpg")];
    const doc: ProjectDoc = {
      ...baseDoc(),
      photos: [basePhoto("/photos/a.jpg"), basePhoto("/photos/b.jpg")],
    };
    const requestId = store.getState().beginProjectLoad("/tmp/a.lumi");
    expect(
      store
        .getState()
        .commitProjectSnapshot(requestId, buildProjectSnapshot(assets, doc, "project-1")),
    ).toBe(true);
    store.getState().finishProjectLoad(requestId);

    store.getState().removePhoto("photo-b");
    const changeset = buildChangeSet(store.getState(), "req-5");
    expect(changeset).not.toBeNull();
    expect(changeset!.operations).toContainEqual({
      type: "removePhoto",
      photo: "/photos/b.jpg",
    });
  });

  it("新增照片后再次保存不会重复 addPhoto", () => {
    const store = openStore();
    const added = makePhoto("photo-c", "/photos/c.jpg");
    store.getState().addPhotos([added]);
    const first = buildChangeSet(store.getState(), "req-6");
    expect(first!.operations).toContainEqual(
      expect.objectContaining({ type: "addPhoto" }),
    );

    // 保存成功后刷新基线；再编辑一次，不得再次 addPhoto。
    store.getState().setPersistenceBaseline({
      ...buildProjectDoc(store.getState()),
      projectUuid: "project-uuid-1",
      revision: 8,
    });
    store.getState().setActive("photo-c");
    store.getState().updateParam("contrast", 9);
    const second = buildChangeSet(store.getState(), "req-7");
    expect(second!.operations.some((op) => op.type === "addPhoto")).toBe(false);
    expect(second!.operations).toContainEqual(
      expect.objectContaining({ type: "updatePhotoParams", photo: "/photos/c.jpg" }),
    );
  });

  it("buildFieldPatch 保留显式 null 并忽略未变化字段", () => {
    const patch = buildFieldPatch(
      { exposure: 0, metadata: { camera: "X" }, lut: { path: "/a.cube" } },
      { exposure: 0, metadata: null, lut: { path: "/a.cube" } },
    );
    expect(patch).toEqual({ metadata: null });
  });

  it("buildFieldPatch 对浮点使用容差、对数组整体替换", () => {
    expect(buildFieldPatch({ exposure: 12 }, { exposure: 12.00001 })).toEqual({});
    expect(buildFieldPatch({ exposure: 12 }, { exposure: 12.5 })).toEqual({ exposure: 12.5 });
    expect(buildFieldPatch({ curves: [1, 2] }, { curves: [1, 3] })).toEqual({ curves: [1, 3] });
  });

  it("嵌套对象只提交变化的分支", () => {
    const patch = buildFieldPatch(
      { beauty: { skinSmooth: 0, texture: 0 } },
      { beauty: { skinSmooth: 8, texture: 0 } },
    );
    expect(patch).toEqual({ beauty: { skinSmooth: 8 } });
  });
});
