import { describe, expect, it } from "vite-plus/test";
import type { LensGroupStatusV1, LensGroupV1, LensProfileV1 } from "../../../app/types";
import {
  buildLensProfileStatusKey,
  filterProfilesByNameOrId,
  lensProfileSourceLabel,
  outOfSyncLensGroupIds,
} from "./lensProfilesUtils";

describe("lensProfilesUtils", () => {
  it("maps source labels", () => {
    const tr = (key: string) => key;
    expect(lensProfileSourceLabel(tr, "manual")).toBe("Manual");
    expect(lensProfileSourceLabel(tr, "opencv")).toBe("OpenCV import");
    expect(lensProfileSourceLabel(tr, "aura_exchange")).toBe("Panobella Exchange import");
    expect(lensProfileSourceLabel(tr, "other")).toBe("Unknown source");
  });

  it("filters and sorts by name/id", () => {
    const profiles: LensProfileV1[] = [
      { id: "p-2", name: "Beta" },
      { id: "p-1", name: "Alpha" },
      { id: "z-3", name: "Gamma" },
    ];

    expect(filterProfilesByNameOrId(profiles, "").map((p) => p.id)).toEqual(["p-1", "p-2", "z-3"]);
    expect(filterProfilesByNameOrId(profiles, "p-").map((p) => p.id)).toEqual(["p-1", "p-2"]);
    expect(filterProfilesByNameOrId(profiles, "gamma").map((p) => p.id)).toEqual(["z-3"]);
  });

  it("builds deterministic status key", () => {
    const keyA = buildLensProfileStatusKey({
      profiles: [{ id: "p1", name: "One" }],
      bindings: { lg0: { profile_id: "p1", locked: false, applied_payload_hash: "h1" } },
      lensGroups: [{ id: "lg0" }],
    });
    const keyB = buildLensProfileStatusKey({
      profiles: [{ id: "p1", name: "One" }],
      bindings: { lg0: { profile_id: "p1", locked: false, applied_payload_hash: "h1" } },
      lensGroups: [{ id: "lg0" }],
    });
    const keyC = buildLensProfileStatusKey({
      profiles: [{ id: "p2", name: "Two" }],
      bindings: { lg0: { profile_id: "p2", locked: false, applied_payload_hash: "h2" } },
      lensGroups: [{ id: "lg0" }],
    });

    expect(keyA).toBe(keyB);
    expect(keyA).not.toBe(keyC);
  });

  it("extracts out-of-sync lens groups", () => {
    const statusRows: LensGroupStatusV1[] = [
      { lens_group_id: "lg0", status: "in_sync" },
      { lens_group_id: "lg1", status: "out_of_sync" },
      { lens_group_id: "lg2", status: "missing_profile" },
      { lens_group_id: "lg3", status: "out_of_sync" },
    ];
    const ids = outOfSyncLensGroupIds(statusRows);

    expect(ids).toEqual(["lg1", "lg3"]);
  });
});
