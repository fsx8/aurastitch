import { act, renderHook } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vite-plus/test";
import type { ProjectStateResponse } from "../../app/types";
import { makeState } from "../../test/appTestHarness";
import type { RenderExtras } from "../renderer/interop";
import { beginPreviewRender, endPreviewRender } from "./previewRenderStatus";
import { useRenderExtras } from "./useRenderExtras";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("../../runtime", async (original) => ({
  ...(await original<typeof import("../../runtime")>()),
  appInvoke: mocks.invoke,
}));

let answers: Array<(extras: RenderExtras | null) => void>;
beforeEach(() => {
  answers = [];
  mocks.invoke.mockReset();
  mocks.invoke.mockImplementation(() => new Promise((resolve) => answers.push(resolve)));
});

const answer = (index: number, value: RenderExtras | null) =>
  act(async () => answers[index](value));
const finishPreview = (error?: string) =>
  act(() => {
    beginPreviewRender();
    endPreviewRender(error);
  });
const withGain = (gain: number): RenderExtras => ({ gains: { "0": [gain, gain, gain] } });
const state = (): ProjectStateResponse => makeState([{ path: "/a.png", enabled: true }]);
const mount = () =>
  renderHook((current: ProjectStateResponse) => useRenderExtras(current), {
    initialProps: state(),
  });

it("reads the extras again after each finished preview, not after a failed one", async () => {
  const view = mount();
  await answer(0, withGain(1));
  finishPreview("no preview");
  expect(mocks.invoke).toHaveBeenCalledTimes(1);
  finishPreview();
  expect(mocks.invoke).toHaveBeenCalledTimes(2);
  await answer(1, withGain(2));
  expect(view.result.current).toEqual(withGain(2));
  expect(mocks.invoke).toHaveBeenCalledTimes(2);
});

it("drops an answer that a later preview has overtaken", async () => {
  const view = mount();
  finishPreview();
  await answer(1, withGain(2));
  await answer(0, withGain(1));
  expect(view.result.current).toEqual(withGain(2));
});

it("drops an answer for an older project state and asks again", async () => {
  const view = mount();
  view.rerender(state());
  await answer(0, withGain(1));
  expect(view.result.current).toBeNull();
  expect(mocks.invoke).toHaveBeenCalledTimes(2);
  await answer(1, withGain(2));
  expect(view.result.current).toEqual(withGain(2));
});
