import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import React, { useState } from "react";
import { describe, expect, it } from "vite-plus/test";
import { DialogsOutlet, DialogsProvider, useDialogs } from "./useDialogs";

function Harness(props: { danger?: boolean }) {
  const dialogs = useDialogs();
  const [result, setResult] = useState<string>("(none)");
  return (
    <div>
      <button
        onClick={() => {
          void dialogs
            .confirm({ title: "Confirm", message: "Proceed?", danger: !!props.danger })
            .then((ok) => setResult(ok ? "yes" : "no"));
        }}
      >
        Open
      </button>
      <div aria-label="result">{result}</div>
    </div>
  );
}

function DontShowAgainHarness() {
  const dialogs = useDialogs();
  const [result, setResult] = useState<string>("(none)");
  return (
    <div>
      <button
        onClick={() => {
          void dialogs
            .confirmDontShowAgain({
              title: "Remove frames?",
              message: "This removes 1 frame(s).",
              confirmText: "Remove",
              danger: true,
              defaultAction: "cancel",
              checkboxLabel: "Don't show again",
            })
            .then((r) =>
              setResult(`${r.confirmed ? "yes" : "no"}/${r.dontShowAgain ? "remember" : "forget"}`),
            );
        }}
      >
        Open remove
      </button>
      <div aria-label="result">{result}</div>
    </div>
  );
}

function FormHarness() {
  const dialogs = useDialogs();
  const [result, setResult] = useState<string>("(none)");
  return (
    <div>
      <button
        onClick={() => {
          void dialogs
            .form({
              title: "Form",
              confirmText: "Apply",
              fields: [
                {
                  id: "name",
                  label: "Name",
                  type: "text",
                  initialValue: "",
                  validate: (value) => (!value.trim() ? "Name is required" : null),
                },
              ],
            })
            .then((values) => setResult(values?.name ?? "cancelled"));
        }}
      >
        Open form
      </button>
      <div aria-label="form-result">{result}</div>
    </div>
  );
}

function renderWithDialogs(node: React.ReactNode) {
  return render(
    <DialogsProvider>
      {node}
      <DialogsOutlet />
    </DialogsProvider>,
  );
}

describe("dialogs", () => {
  it("confirm defaults to confirm on Enter for non-danger", async () => {
    const user = userEvent.setup();
    renderWithDialogs(<Harness />);
    const open = screen.getByRole("button", { name: "Open" });
    open.focus();
    fireEvent.click(open);

    const dlg = await screen.findByRole("dialog");
    expect(dlg).toBeInTheDocument();
    // Focus lands on the confirm button for non-danger.
    await waitFor(() => expect(screen.getByRole("button", { name: "Confirm" })).toHaveFocus());
    await user.keyboard("{Enter}");

    await waitFor(() => expect(screen.getByLabelText("result")).toHaveTextContent("yes"));
  });

  it("confirm defaults to cancel on Enter for danger", async () => {
    const user = userEvent.setup();
    renderWithDialogs(<Harness danger />);
    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    const dlg = await screen.findByRole("dialog");
    await waitFor(() => expect(screen.getByRole("button", { name: "Cancel" })).toHaveFocus());
    await user.keyboard("{Enter}");
    await waitFor(() => expect(screen.getByLabelText("result")).toHaveTextContent("no"));
  });

  it("restores focus to invoking control on close", async () => {
    renderWithDialogs(<Harness />);
    const open = screen.getByRole("button", { name: "Open" });
    open.focus();
    fireEvent.click(open);
    const dlg = await screen.findByRole("dialog");
    fireEvent.keyDown(dlg, { key: "Escape" });
    await waitFor(() => expect(open).toHaveFocus());
  });

  it("shows field-level validation for form dialogs", async () => {
    renderWithDialogs(<FormHarness />);
    fireEvent.click(screen.getByRole("button", { name: "Open form" }));
    const input = await screen.findByRole("textbox");
    fireEvent.blur(input);
    expect(await screen.findByText("Name is required")).toBeInTheDocument();
    fireEvent.change(input, { target: { value: "Profile" } });
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    await waitFor(() => expect(screen.getByLabelText("form-result")).toHaveTextContent("Profile"));
  });

  it("queues dialogs through the shared outlet without local rendering", async () => {
    renderWithDialogs(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(await screen.findByRole("dialog")).toBeInTheDocument();
  });

  it("confirmDontShowAgain resolves the checkbox with the confirmation", async () => {
    renderWithDialogs(<DontShowAgainHarness />);
    fireEvent.click(screen.getByRole("button", { name: "Open remove" }));
    expect(await screen.findByRole("dialog")).toBeInTheDocument();
    // Danger dialogs default the action to cancel: Enter must NOT remove.
    fireEvent.keyDown(screen.getByText("This removes 1 frame(s)."), { key: "Enter" });
    await waitFor(() => expect(screen.getByLabelText("result")).toHaveTextContent("no/forget"));

    // Confirm without the checkbox.
    fireEvent.click(screen.getByRole("button", { name: "Open remove" }));
    fireEvent.click(await screen.findByRole("button", { name: "Remove" }));
    await waitFor(() => expect(screen.getByLabelText("result")).toHaveTextContent("yes/forget"));

    // Confirm WITH the checkbox ticked.
    fireEvent.click(screen.getByRole("button", { name: "Open remove" }));
    const checkbox = await screen.findByRole("checkbox");
    fireEvent.click(checkbox);
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(screen.getByLabelText("result")).toHaveTextContent("yes/remember"));
  });

  it("cancel/dismiss of confirmDontShowAgain never persists the preference", async () => {
    renderWithDialogs(<DontShowAgainHarness />);
    fireEvent.click(screen.getByRole("button", { name: "Open remove" }));
    fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.getByLabelText("result")).toHaveTextContent("no/forget"));
  });
});
