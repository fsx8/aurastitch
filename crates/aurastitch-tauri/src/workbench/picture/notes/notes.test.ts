import { describe, expect, it } from "vite-plus/test";
import type { AnnotationDocumentV1 } from "../../../app/types";
import { notesOf, withNote, withoutNote } from "./notes";

const at: [number, number] = [0.25, 0.5];
const box = { x: 0.1, y: 0.2, width: 0.3, height: 0.4 };

describe("notes of a project", () => {
  it("become a pin, a pin with text or a box", () => {
    let doc = withNote(null, "a", { at }, "");
    doc = withNote(doc, "b", { at }, " Wire ");
    doc = withNote(doc, "c", { box }, "Sky");
    expect(doc.layers[0].annotations.map(({ geometry }) => geometry.type)).toEqual([
      "marker",
      "note",
      "rect",
    ]);
    expect(notesOf(doc)).toEqual([
      { id: "a", text: "", place: { at }, locked: false },
      { id: "b", text: "Wire", place: { at }, locked: false },
      { id: "c", text: "Sky", place: { box }, locked: false },
    ]);
  });

  it("are changed in place and deleted for good", () => {
    const doc = withNote(withNote(null, "a", { at }, "One"), "b", { at }, "Two");
    expect(notesOf(withNote(doc, "a", { at }, "1")).map(({ text }) => text)).toEqual(["1", "Two"]);
    const less = withoutNote(doc, "a");
    expect(notesOf(less).map(({ id }) => id)).toEqual(["b"]);
    expect(less.deleted_annotation_ids).toEqual(["a"]);
  });

  it("respect hidden and locked layers of older projects", () => {
    const [layer] = withNote(null, "a", { at }, "x").layers;
    const doc: AnnotationDocumentV1 = {
      version: 1,
      layers: [
        { ...layer, id: "1", locked: true },
        { ...layer, id: "2", visible: false },
      ],
    };
    expect(notesOf(doc)).toEqual([{ id: "a", text: "x", place: { at }, locked: true }]);
    const more = withNote(doc, "b", { at }, "new");
    expect(more.layers).toHaveLength(3);
    expect(more.layers[2].annotations.map(({ id }) => id)).toEqual(["b"]);
  });
});
