import { beforeEach, describe, expect, it } from "vite-plus/test";
import {
  isRemoveImagesConfirmSuppressed,
  setRemoveImagesConfirmSuppressed,
} from "./removeImagesConfirmPreference";

describe("remove-images confirm preference", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("defaults to showing the confirmation", () => {
    expect(isRemoveImagesConfirmSuppressed()).toBe(false);
  });

  it("persists suppression until cleared", () => {
    setRemoveImagesConfirmSuppressed(true);
    expect(isRemoveImagesConfirmSuppressed()).toBe(true);
    setRemoveImagesConfirmSuppressed(false);
    expect(isRemoveImagesConfirmSuppressed()).toBe(false);
  });
});
