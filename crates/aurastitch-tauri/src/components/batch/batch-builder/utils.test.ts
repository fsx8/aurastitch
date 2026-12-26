import { describe, expect, it } from "vite-plus/test";
import type { GroupingManifestGroupV1 } from "./types";
import { loadPresets, memberPathsForGroup, reconcileGroupAfterMembershipEdit } from "./utils";

function makeGroup(): GroupingManifestGroupV1 {
  return {
    id: "g1",
    name: null,
    capture_time: "2026-01-01T00:00:00Z",
    slots: {
      cam0: ["a.jpg", "b.jpg"],
      cam1: ["b.jpg", "c.jpg"],
    },
    brackets: [{ id: "br-1", images: ["a.jpg", "c.jpg", "z.jpg", "a.jpg"] }],
  };
}

describe("batch-builder utils", () => {
  it("collects unique member paths while preserving first appearance order", () => {
    expect(memberPathsForGroup(makeGroup())).toEqual(["a.jpg", "b.jpg", "c.jpg"]);
  });

  it("reconciles group identity and removes invalid bracket members", () => {
    const group = makeGroup();
    reconcileGroupAfterMembershipEdit(group);
    expect(group.capture_time).toBeNull();
    expect(group.id.startsWith("group-")).toBe(true);
    expect(group.brackets?.[0]?.images).toEqual(["a.jpg", "c.jpg"]);
  });

  it("loads valid presets from storage payload", () => {
    const payload = JSON.stringify([
      { name: "preset-a", config: { version: 1 } },
      { name: 2, config: { version: 1 } },
    ]);
    const presets = loadPresets(payload);
    expect(presets).toHaveLength(1);
    expect(presets[0].name).toBe("preset-a");
  });
});
