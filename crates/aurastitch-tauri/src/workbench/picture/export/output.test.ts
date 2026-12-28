import { describe, expect, it } from "vitest";
import { writtenName } from "./output";

describe("writtenName", () => {
  it("follows the format chosen after the file", () => {
    expect(writtenName("panorama.jpg", "tiff")).toBe("panorama.tif");
    expect(writtenName("my.shot.tif", "jpeg")).toBe("my.shot.jpg");
    expect(writtenName("panorama", "png16")).toBe("panorama.png");
  });
});
