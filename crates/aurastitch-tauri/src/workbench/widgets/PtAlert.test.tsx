import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { describe, expect, it, vi } from "vite-plus/test";
import { useWarningAck } from "../../app/hooks/useWarningAck";
import { useAppStore, AppStoreProvider } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import { PtAlert } from "./PtAlert";

describe("PtAlert", () => {
  const baseProps = {
    open: true,
    kind: "warning" as const,
    title: "Control points were edited",
    message: "The optimizer will re-solve from the edited control points.",
    buttons: [{ label: "OK", onClick: () => {}, variant: "primary" as const }],
  };

  it("renders the alert pattern with badge, message and buttons", () => {
    render(<PtAlert {...baseProps} />);
    expect(
      screen.getByRole("alertdialog", { name: "Control points were edited" }),
    ).toBeInTheDocument();
    expect(screen.getByText(/re-solve from the edited/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "OK" })).toBeInTheDocument();
  });

  it("renders nothing when closed", () => {
    render(<PtAlert {...baseProps} open={false} />);
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("shows the do-not-show-again row and reports toggles", () => {
    const onChange = vi.fn();
    render(
      <PtAlert
        {...baseProps}
        dontShowAgain={{ checked: false, onChange, label: "Do not show again" }}
      />,
    );
    fireEvent.click(screen.getByRole("checkbox", { name: "Do not show again" }));
    expect(onChange).toHaveBeenCalledWith(true);
  });

  it("closes from a backdrop click but not from clicks inside the alert", () => {
    const onClose = vi.fn();
    render(<PtAlert {...baseProps} onClose={onClose} />);
    const backdrop = document.querySelector(".pt-alert-backdrop") as HTMLElement;
    fireEvent.mouseDown(backdrop, { target: backdrop });
    expect(onClose).toHaveBeenCalledTimes(1);

    onClose.mockClear();
    fireEvent.mouseDown(screen.getByRole("alertdialog"));
    expect(onClose).not.toHaveBeenCalled();
  });
});

/** useWarningAck reads the store draft at call time (the ack/mode
 * race fix) — the probe renders inside the provider so the call-time read
 * sees the mirrored project state. */
function AckProbe(props: {
  warningId: string;
  prefsDraft: null;
  state: ProjectStateResponse | null;
  onAcknowledge: (fingerprint?: string) => void;
}) {
  return (
    <AppStoreProvider>
      <AckProbeInner {...props} />
    </AppStoreProvider>
  );
}

function AckProbeInner(props: {
  warningId: string;
  prefsDraft: null;
  state: ProjectStateResponse | null;
  onAcknowledge: (fingerprint?: string) => void;
}) {
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const prefsDraft = useAppStore((store) => store.prefsDraft);
  const setPrefsDraft = useAppStore((store) => store.setPrefsDraft);
  React.useEffect(() => {
    if (props.state) applyProjectState(props.state);
  }, [props.state, applyProjectState]);
  const { acknowledged, acknowledge } = useWarningAck(props.warningId, {
    prefsDraft,
    projectState: props.state,
    setPrefsDraft,
    setProjectState: () => {},
    setError: () => {},
  });
  return (
    <div>
      <div data-testid="acked">{String(acknowledged)}</div>
      <button onClick={() => void acknowledge("fp-1").then(() => props.onAcknowledge("fp-1"))}>
        ack
      </button>
    </div>
  );
}

describe("useWarningAck", () => {
  function makeState(acks: Record<string, string>): ProjectStateResponse {
    return {
      preferences: {
        version: 1,
        language: "en",
        ui_mode: "advanced",
        theme: null,
        accent: null,
        warning_acknowledgements: acks,
      },
    } as unknown as ProjectStateResponse;
  }

  it("reports unacknowledged by default and acknowledges with a fingerprint", async () => {
    const onAcknowledge = vi.fn();
    render(
      <AckProbe
        warningId="cp_modified_warning"
        prefsDraft={null}
        state={makeState({})}
        onAcknowledge={onAcknowledge}
      />,
    );

    expect(screen.getByTestId("acked").textContent).toBe("false");
    fireEvent.click(screen.getByRole("button", { name: "ack" }));

    await waitFor(() => {
      expect(onAcknowledge).toHaveBeenCalledWith("fp-1");
    });
  });

  it("honors a stored acknowledgement on second show", async () => {
    render(
      <AckProbe
        warningId="cp_modified_warning"
        prefsDraft={null}
        state={makeState({ cp_modified_warning: "fp-1" })}
        onAcknowledge={() => {}}
      />,
    );
    // The stored acknowledgement arrives through the store mirror (effect).
    expect(await screen.findByTestId("acked")).toHaveTextContent("true");
  });
});
