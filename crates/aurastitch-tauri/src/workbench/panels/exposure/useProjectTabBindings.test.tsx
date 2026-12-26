import { fireEvent, render, screen } from "@testing-library/react";
import React from "react";
import { describe, expect, it } from "vite-plus/test";
import { AppStoreProvider, useAppStore } from "../../../app/store";
import { useProjectTabBindings } from "./useProjectTabBindings";

function Harness() {
  const { state, onHelp } = useProjectTabBindings("tab.masking");
  const setProjectState = useAppStore((store) => store.setProjectState);
  const helpOpen = useAppStore((store) => store.helpOpen);
  const helpId = useAppStore((store) => store.helpId);

  return (
    <div>
      <button
        onClick={() =>
          setProjectState({
            project_path: "/tmp/project.json",
            preferences: { ui_mode: "advanced" },
          } as any)
        }
      >
        seed-state
      </button>
      <button onClick={onHelp}>open-help</button>
      <div aria-label="has-state">{state ? "yes" : "no"}</div>
      <div aria-label="help-open">{helpOpen ? "yes" : "no"}</div>
      <div aria-label="help-id">{helpId ?? "(none)"}</div>
    </div>
  );
}

describe("useProjectTabBindings", () => {
  it("reads project state and wires help actions", () => {
    render(
      <AppStoreProvider>
        <Harness />
      </AppStoreProvider>,
    );

    expect(screen.getByLabelText("has-state")).toHaveTextContent("no");

    fireEvent.click(screen.getByRole("button", { name: "seed-state" }));
    expect(screen.getByLabelText("has-state")).toHaveTextContent("yes");

    fireEvent.click(screen.getByRole("button", { name: "open-help" }));
    expect(screen.getByLabelText("help-open")).toHaveTextContent("yes");
    expect(screen.getByLabelText("help-id")).toHaveTextContent("tab.masking");
  });
});
