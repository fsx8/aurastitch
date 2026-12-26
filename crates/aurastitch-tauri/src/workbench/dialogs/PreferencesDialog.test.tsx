import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import React from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { normalizePreferences } from "../../app/preferences";
import { AppStoreProvider, useAppStoreApi, type AppStore, type AppStoreApi } from "../../app/store";
import type { GpuDeviceInfo, GpuRenderDiagnostics } from "../../app/types";
import { renderWithI18n } from "../../test/renderWithI18n";

/**
 * GPU section of the Preferences ▸ Advanced tab (options.gpuacceleration.*
 * parity): the shipped default is Automatic (GPU-prefer with the automatic
 * CPU fallback), Off stays selectable as the CPU-only escape hatch, a
 * specific device pins an enumerated adapter, an empty adapter list says so
 * honestly once enumeration settled, and the diagnostics readout surfaces
 * the last render's GPU/CPU path (with the renderer's fallback reason) plus
 * one compact chip per recorded non-warp stage (ADR-0029/0031 telemetry).
 */

vi.mock("../../runtime", () => ({
  appInvoke: vi.fn(async () => null),
  appPreviewImage: vi.fn(),
  revokePreviewUrl: vi.fn(),
}));

import { appInvoke } from "../../runtime";
import { PreferencesDialog } from "./PreferencesDialog";

const mockedInvoke = vi.mocked(appInvoke);

let storeRef: AppStoreApi | null = null;

function StoreProbe(props: { seed?: Partial<AppStore> }) {
  const store = useAppStoreApi();
  React.useEffect(() => {
    storeRef = store;
    store.setState({
      prefsDraft: normalizePreferences(null),
      ...props.seed,
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return null;
}

const DEVICES: GpuDeviceInfo[] = [
  {
    id: "metal:106b:0000:Apple M1",
    name: "Apple M1",
    backend: "Metal",
    device_type: "IntegratedGpu",
    vendor: 0x106b,
    device: 0,
  },
  {
    id: "vulkan:10de:1b80:RTX 1080",
    name: "RTX 1080",
    backend: "Vulkan",
    device_type: "DiscreteGpu",
    vendor: 0x10de,
    device: 0x1b80,
  },
];

function openAdvancedTab() {
  fireEvent.click(screen.getByTestId("prefs-tab-advanced"));
}

function renderDialog(seed?: Partial<AppStore>, onClose = () => {}) {
  return renderWithI18n(
    <AppStoreProvider>
      <StoreProbe seed={seed} />
      <PreferencesDialog open onClose={onClose} />
    </AppStoreProvider>,
  );
}

describe("PreferencesDialog GPU section", () => {
  beforeEach(() => {
    mockedInvoke.mockReset();
    mockedInvoke.mockImplementation(async () => null);
    storeRef = null;
  });

  it("keeps the dialog open and reports a failed preferences save", async () => {
    const onClose = vi.fn();
    mockedInvoke.mockImplementation(async (command) => {
      if (command === "settings_set_preferences") throw new Error("disk full");
      return null;
    });
    renderDialog({ applyProjectState: vi.fn() }, onClose);
    fireEvent.click(await screen.findByRole("button", { name: "OK" }));
    expect(await screen.findByText("Error: disk full")).toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("ships the GPU-prefer default (Automatic) with the CPU escape hatch available", async () => {
    renderDialog();
    openAdvancedTab();

    const select = await screen.findByLabelText("GPU acceleration");
    // The shipped default is GPU-prefer (Automatic) with the CPU fallback.
    expect(select).toHaveValue("if_available");
    expect(screen.queryByLabelText("GPU device")).not.toBeInTheDocument();

    // CPU-only escape hatch is one click away (the dialog holds a local
    // draft with OK/Cancel semantics; the select reflects it).
    fireEvent.change(select, { target: { value: "off" } });
    expect(select).toHaveValue("off");
  });

  it("keeps unsaved settings when live preferences or background state refreshes", async () => {
    renderDialog();
    openAdvancedTab();
    const gpu = await screen.findByLabelText("GPU acceleration");
    fireEvent.change(gpu, { target: { value: "off" } });
    act(() =>
      storeRef!.setState((state) => ({
        prefsDraft: normalizePreferences({ ...state.prefsDraft!, theme: "light" }),
      })),
    );
    expect(gpu).toHaveValue("off");
  });

  it("shows the specific-device dropdown with adapter type/backend labels once chosen", async () => {
    renderDialog({ gpuDevices: DEVICES, gpuDevicesLoaded: true });
    openAdvancedTab();

    fireEvent.change(await screen.findByLabelText("GPU acceleration"), {
      target: { value: "specific" },
    });
    const deviceSelect = await screen.findByLabelText("GPU device");
    // Labels carry the driver-side info (device type + backend), not just a name.
    const options = Array.from((deviceSelect as HTMLSelectElement).options);
    expect(
      options.some(
        (o) => o.value === "metal:106b:0000:Apple M1" && o.textContent?.includes("Metal"),
      ),
    ).toBe(true);
    expect(
      options.some(
        (o) => o.textContent?.includes("DiscreteGpu") && o.textContent?.includes("Vulkan"),
      ),
    ).toBe(true);

    fireEvent.change(deviceSelect, { target: { value: "vulkan:10de:1b80:RTX 1080" } });
    expect(deviceSelect).toHaveValue("vulkan:10de:1b80:RTX 1080");
  });

  it("says honestly when no adapters exist (only after enumeration settled)", async () => {
    // Still enumerating: no premature "no adapters" claim.
    renderDialog({ gpuDevices: [], gpuDevicesLoaded: false });
    openAdvancedTab();
    expect(screen.queryByText(/No GPU adapters were found/)).not.toBeInTheDocument();

    // Enumeration settled empty: the CPU-fallback note appears.
    storeRef?.setState({ gpuDevicesLoaded: true });
    expect(await screen.findByText(/No GPU adapters were found/)).toBeInTheDocument();
  });

  it("surfaces the last render's GPU path from the diagnostics telemetry", async () => {
    const diag: GpuRenderDiagnostics = {
      requested: true,
      used: true,
      supported: true,
      fallback_reason: null,
      selected_device_id: "metal:106b:0000:Apple M1",
      selected_device_name: "Apple M1",
      selected_backend: "Metal",
      stages: [],
      recorded_at: "2026-10-13T00:00:00Z",
    };
    mockedInvoke.mockImplementation(async (cmd: string) =>
      cmd === "settings_get_gpu_render_diagnostics" ? diag : null,
    );
    renderDialog({ gpuDevices: DEVICES, gpuDevicesLoaded: true });
    openAdvancedTab();

    expect(await screen.findByTestId("gpu-render-diagnostics")).toHaveTextContent(
      "Last render: GPU (Metal) — Apple M1",
    );
  });

  it("surfaces a CPU fallback with the renderer's own reason", async () => {
    const diag: GpuRenderDiagnostics = {
      requested: true,
      used: false,
      supported: true,
      fallback_reason: "gpu warp init failed",
      selected_device_id: null,
      selected_device_name: null,
      selected_backend: null,
      stages: [],
      recorded_at: "2026-10-13T00:00:00Z",
    };
    mockedInvoke.mockImplementation(async (cmd: string) =>
      cmd === "settings_get_gpu_render_diagnostics" ? diag : null,
    );
    renderDialog({ gpuDevices: [], gpuDevicesLoaded: true });
    openAdvancedTab();

    expect(await screen.findByTestId("gpu-render-diagnostics")).toHaveTextContent(
      "Last render: CPU — GPU fallback (gpu warp init failed)",
    );
  });

  it("stays quiet until the first telemetry exists", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) =>
      cmd === "settings_get_gpu_render_diagnostics" ? null : null,
    );
    renderDialog();
    openAdvancedTab();

    await waitFor(() =>
      expect(mockedInvoke).toHaveBeenCalledWith("settings_get_gpu_render_diagnostics"),
    );
    expect(screen.queryByTestId("gpu-render-diagnostics")).not.toBeInTheDocument();
  });

  it("renders one stage chip per recorded stage with the GPU variant", async () => {
    const diag: GpuRenderDiagnostics = {
      requested: true,
      used: true,
      supported: true,
      fallback_reason: null,
      selected_device_id: "metal:106b:0000:Apple M1",
      selected_device_name: "Apple M1",
      selected_backend: "Metal",
      stages: [
        { stage: "blend", used: true, fallback_reason: null },
        { stage: "fill", used: true, fallback_reason: null },
        { stage: "fused", used: true, fallback_reason: null },
      ],
      recorded_at: "2026-10-16T00:00:00Z",
    };
    mockedInvoke.mockImplementation(async (cmd: string) =>
      cmd === "settings_get_gpu_render_diagnostics" ? diag : null,
    );
    renderDialog({ gpuDevices: DEVICES, gpuDevicesLoaded: true });
    openAdvancedTab();

    const list = await screen.findByTestId("gpu-stage-list");
    expect(list.children).toHaveLength(3);
    expect(screen.getByTestId("gpu-stage-blend")).toHaveTextContent("Stage blend: GPU");
    expect(screen.getByTestId("gpu-stage-fill")).toHaveTextContent("Stage fill: GPU");
    expect(screen.getByTestId("gpu-stage-fused")).toHaveTextContent("Stage fused: GPU");
    expect(screen.getByTestId("gpu-stage-blend")).not.toHaveClass("pt-gpu-stage-fallback");
    expect(screen.getByTestId("gpu-stage-fused")).not.toHaveClass("pt-gpu-stage-fallback");
  });

  it("renders the CPU-fallback chip variant with the stage's own reason", async () => {
    const diag: GpuRenderDiagnostics = {
      requested: true,
      used: true,
      supported: true,
      fallback_reason: null,
      selected_device_id: "metal:106b:0000:Apple M1",
      selected_device_name: "Apple M1",
      selected_backend: "Metal",
      stages: [
        { stage: "dither", used: false, fallback_reason: "tile exceeds the fused shape limits" },
        { stage: "tonemap", used: true, fallback_reason: null },
      ],
      recorded_at: "2026-10-16T00:00:00Z",
    };
    mockedInvoke.mockImplementation(async (cmd: string) =>
      cmd === "settings_get_gpu_render_diagnostics" ? diag : null,
    );
    renderDialog({ gpuDevices: DEVICES, gpuDevicesLoaded: true });
    openAdvancedTab();

    const dither = await screen.findByTestId("gpu-stage-dither");
    expect(dither).toHaveTextContent(
      "Stage dither: CPU — fallback (tile exceeds the fused shape limits)",
    );
    expect(dither).toHaveClass("pt-gpu-stage-fallback");
    // A stage that ran on the GPU keeps the plain variant next to it.
    expect(screen.getByTestId("gpu-stage-tonemap")).toHaveTextContent("Stage tonemap: GPU");
    expect(screen.getByTestId("gpu-stage-tonemap")).not.toHaveClass("pt-gpu-stage-fallback");
  });

  it("renders no stage chips when the last report recorded none", async () => {
    // stages: [] means "no GPU stage story" (GPU off, or a report that
    // predates the fields) — nothing beyond the path-level line may appear.
    const diag: GpuRenderDiagnostics = {
      requested: false,
      used: false,
      supported: null,
      fallback_reason: null,
      selected_device_id: null,
      selected_device_name: null,
      selected_backend: null,
      stages: [],
      recorded_at: "2026-10-16T00:00:00Z",
    };
    mockedInvoke.mockImplementation(async (cmd: string) =>
      cmd === "settings_get_gpu_render_diagnostics" ? diag : null,
    );
    renderDialog();
    openAdvancedTab();

    expect(await screen.findByTestId("gpu-render-diagnostics")).toHaveTextContent(
      "Last render: CPU",
    );
    expect(screen.queryByTestId("gpu-stage-list")).not.toBeInTheDocument();
  });
});
