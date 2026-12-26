import { fireEvent, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../app/runtime", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../app/runtime")>();
  return {
    ...actual,
    appInvoke: vi.fn(),
  };
});

import { appInvoke } from "../../app/runtime";
import { renderWithI18n } from "../../test/renderWithI18n";
import { AboutDialog } from "./AboutDialog";

const mockedInvoke = vi.mocked(appInvoke);

const LATEST = {
  file: "crash-2026-10-14T10-00-00.000000000plus02-00-4242.json",
  created_at: "2026-10-14T10:00:00+02:00",
  message: "boom in renderer",
};
const LATEST_JSON = JSON.stringify({
  schema: "aurastitch.crash.v1",
  message: "boom in renderer",
});

function renderAbout() {
  const frame = { open: true, x: 0, y: 0, width: 640, height: 480, z: 1 };
  return renderWithI18n(
    <AboutDialog
      frame={frame}
      topZ={1}
      onFocus={() => {}}
      onClose={() => {}}
      onMove={() => {}}
      onResize={() => {}}
    />
  );
}

describe("AboutDialog crash report row", () => {
  let writeText: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    mockedInvoke.mockReset();
    writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
  });

  it("shows a muted empty state when no crash reports exist", async () => {
    mockedInvoke.mockResolvedValue([]);
    const { queryByTestId, getByTestId } = renderAbout();
    await waitFor(() =>
      expect(mockedInvoke).toHaveBeenCalledWith("crash_reports_recent")
    );
    // The row stays visible with an explanatory empty state instead of
    // disappearing (the feature used to be undiscoverable).
    expect(getByTestId("crash-report-row")).toBeInTheDocument();
    expect(getByTestId("crash-report-row").textContent).toContain(
      "No crash reports recorded."
    );
    expect(queryByTestId("crash-report-row")?.textContent).not.toContain(
      "Copy crash report"
    );
    expect(writeText).not.toHaveBeenCalled();
  });

  it("copies the newest report verbatim to the clipboard", async () => {
    mockedInvoke.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "crash_reports_recent") return Promise.resolve([LATEST]);
      if (cmd === "crash_report_read") {
        expect(args).toEqual({ file: LATEST.file });
        return Promise.resolve(LATEST_JSON);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderAbout();

    const row = await screen.findByTestId("crash-report-row");
    expect(row).toHaveTextContent("The app recorded 1 local crash report(s).");
    expect(row).toHaveTextContent(LATEST.created_at);

    fireEvent.click(
      screen.getByRole("button", { name: "Copy crash report" })
    );
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(LATEST_JSON));
    expect(await screen.findByRole("status")).toHaveTextContent("Copied.");
  });

  it("surfaces a read failure instead of writing the clipboard", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "crash_reports_recent") return Promise.resolve([LATEST]);
      return Promise.reject(new Error("no such crash report"));
    });

    renderAbout();

    await screen.findByTestId("crash-report-row");
    fireEvent.click(
      screen.getByRole("button", { name: "Copy crash report" })
    );
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent(
        "no such crash report"
      )
    );
    expect(writeText).not.toHaveBeenCalled();
  });
});
