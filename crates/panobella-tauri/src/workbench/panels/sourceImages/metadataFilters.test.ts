import { describe, expect, it } from "vite-plus/test";
import { filterMetadataImages, matchesMetadataFilter } from "./metadataFilters";

function image(overrides: Record<string, unknown> = {}) {
  return {
    id: 1,
    image: { path: "/images/a.jpg" },
    lens_group_id: "group-a",
    camera_metadata_override: null,
    exif: {
      make_name: "Canon",
      model_name: "R5",
      lens_model: "24-70",
      focal_length_mm: 35,
      sensor_width_mm: 36,
      sensor_height_mm: 24,
      matched_camera_sensor_db: null,
    },
    ...overrides,
  } as any;
}

describe("metadataFilters", () => {
  it("matches complete metadata by default", () => {
    const result = matchesMetadataFilter(
      image(),
      {},
      { text: "", missing: false, overrides: false, dbMatched: false },
    );
    expect(result).toBe(true);
  });

  it("filters to metadata-missing images when missing flag is enabled", () => {
    const images = [
      image(),
      image({
        id: 2,
        image: { path: "/images/b.jpg" },
        exif: {
          make_name: "",
          model_name: "R5",
          lens_model: "24-70",
          focal_length_mm: 35,
          sensor_width_mm: 36,
          sensor_height_mm: 24,
        },
      }),
    ];
    const filtered = filterMetadataImages(
      images,
      {},
      { text: "", missing: true, overrides: false, dbMatched: false },
    );
    expect(filtered).toHaveLength(1);
    expect(filtered[0].id).toBe(2);
  });

  it("filters by overrides from image or lens-group", () => {
    const images = [
      image({ id: 1, image: { path: "/images/no_override.jpg" }, lens_group_id: "group-a" }),
      image({
        id: 2,
        image: { path: "/images/with_override.jpg" },
        camera_metadata_override: { camera_make: "Canon" },
      }),
    ];
    const filtered = filterMetadataImages(
      images,
      { "group-a": null },
      { text: "", missing: false, overrides: true, dbMatched: false },
    );
    expect(filtered).toHaveLength(1);
    expect(filtered[0].id).toBe(2);
  });

  it("filters by db match and text query", () => {
    const images = [
      image({
        id: 1,
        image: { path: "/images/canon.jpg" },
        exif: { ...image().exif, matched_camera_sensor_db: { stable_id: "a", payload_hash: "b" } },
      }),
      image({
        id: 2,
        image: { path: "/images/sony.jpg" },
        exif: { ...image().exif, make_name: "Sony", matched_camera_sensor_db: null },
      }),
    ];
    const filtered = filterMetadataImages(
      images,
      {},
      { text: "canon", missing: false, overrides: false, dbMatched: true },
    );
    expect(filtered).toHaveLength(1);
    expect(filtered[0].id).toBe(1);
  });
});
