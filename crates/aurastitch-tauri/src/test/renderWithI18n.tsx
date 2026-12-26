import React from "react";
import { render, type RenderOptions } from "@testing-library/react";
import { I18nProvider } from "../i18n";

export function renderWithI18n(
  ui: React.ReactElement,
  options?: Omit<RenderOptions, "wrapper">
) {
  return render(<I18nProvider>{ui}</I18nProvider>, options);
}
