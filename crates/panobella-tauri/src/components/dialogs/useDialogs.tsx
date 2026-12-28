import React, { useCallback, useMemo, useState } from "react";
import { ConfirmDialog } from "./ConfirmDialog";
import { FormDialog, type FormDialogField, type FormDialogValidation } from "./FormDialog";
import { PromptDialog } from "./PromptDialog";

export type ConfirmDialogOptions = {
  title: string;
  message: string;
  danger?: boolean;
  confirmText?: string;
  cancelText?: string;
  defaultAction?: "confirm" | "cancel";
};

export type ConfirmDontShowAgainOptions = ConfirmDialogOptions & {
  /** Label for the "don't show again" checkbox (e.g. "Don't ask again"). */
  checkboxLabel: string;
};

export type ConfirmDontShowAgainResult = {
  confirmed: boolean;
  dontShowAgain: boolean;
};

export type PromptDialogOptions = {
  title: string;
  label: string;
  description?: string | null;
  initialValue?: string;
  placeholder?: string;
  multiline?: boolean;
  inputType?: "text" | "number";
  confirmText?: string;
  cancelText?: string;
  validate?: (value: string) => string | null;
};

export type FormDialogOptions = {
  title: string;
  description?: string | null;
  fields: FormDialogField[];
  confirmText?: string;
  cancelText?: string;
  validate?: (values: Record<string, string>) => FormDialogValidation | null;
};

type ActiveDialog =
  | null
  | ({
      kind: "confirm";
      resolve: (ok: boolean) => void;
    } & ConfirmDialogOptions)
  | ({
      kind: "confirm_remember";
      resolve: (result: ConfirmDontShowAgainResult) => void;
    } & ConfirmDontShowAgainOptions)
  | ({
      kind: "prompt";
      resolve: (value: string | null) => void;
    } & PromptDialogOptions)
  | ({
      kind: "form";
      resolve: (values: Record<string, string> | null) => void;
    } & FormDialogOptions);

type DialogController = {
  active: ActiveDialog;
  confirm: (opts: ConfirmDialogOptions) => Promise<boolean>;
  confirmDontShowAgain: (opts: ConfirmDontShowAgainOptions) => Promise<ConfirmDontShowAgainResult>;
  prompt: (opts: PromptDialogOptions) => Promise<string | null>;
  form: (opts: FormDialogOptions) => Promise<Record<string, string> | null>;
  clear: () => void;
};

export type DialogApi = {
  confirm: DialogController["confirm"];
  confirmDontShowAgain: DialogController["confirmDontShowAgain"];
  prompt: DialogController["prompt"];
  form: DialogController["form"];
  active: boolean;
};

const DialogsContext = React.createContext<DialogController | null>(null);

function useDialogController(): DialogController {
  const [active, setActive] = useState<ActiveDialog>(null);

  // Replacing a still-pending dialog must settle its promise (as cancelled)
  // instead of leaving an awaiter pending forever.
  const replaceActive = useCallback((next: ActiveDialog) => {
    setActive((prev) => {
      if (prev) {
        if (prev.kind === "confirm") prev.resolve(false);
        else if (prev.kind === "confirm_remember")
          prev.resolve({ confirmed: false, dontShowAgain: false });
        else if (prev.kind === "prompt") prev.resolve(null);
        else if (prev.kind === "form") prev.resolve(null);
      }
      return next;
    });
  }, []);

  const confirm = useCallback(
    (opts: ConfirmDialogOptions) => {
      return new Promise<boolean>((resolve) => {
        replaceActive({ kind: "confirm", ...opts, resolve });
      });
    },
    [replaceActive],
  );

  const confirmDontShowAgain = useCallback(
    (opts: ConfirmDontShowAgainOptions) => {
      return new Promise<ConfirmDontShowAgainResult>((resolve) => {
        replaceActive({ kind: "confirm_remember", ...opts, resolve });
      });
    },
    [replaceActive],
  );

  const prompt = useCallback(
    (opts: PromptDialogOptions) => {
      return new Promise<string | null>((resolve) => {
        replaceActive({ kind: "prompt", ...opts, resolve });
      });
    },
    [replaceActive],
  );

  const form = useCallback(
    (opts: FormDialogOptions) => {
      return new Promise<Record<string, string> | null>((resolve) => {
        replaceActive({ kind: "form", ...opts, resolve });
      });
    },
    [replaceActive],
  );

  const clear = useCallback(() => {
    replaceActive(null);
  }, [replaceActive]);

  return useMemo(
    () => ({
      active,
      confirm,
      confirmDontShowAgain,
      prompt,
      form,
      clear,
    }),
    [active, clear, confirm, confirmDontShowAgain, form, prompt],
  );
}

export function DialogsProvider(props: { children: React.ReactNode }) {
  const controller = useDialogController();
  return <DialogsContext.Provider value={controller}>{props.children}</DialogsContext.Provider>;
}

function useDialogsContext(): DialogController {
  const controller = React.useContext(DialogsContext);
  if (!controller) {
    throw new Error("useDialogs must be used within DialogsProvider");
  }
  return controller;
}

export function useDialogs(): DialogApi {
  const controller = useDialogsContext();
  return useMemo(
    () => ({
      confirm: controller.confirm,
      confirmDontShowAgain: controller.confirmDontShowAgain,
      prompt: controller.prompt,
      form: controller.form,
      active: !!controller.active,
    }),
    [
      controller.active,
      controller.confirm,
      controller.confirmDontShowAgain,
      controller.form,
      controller.prompt,
    ],
  );
}

export function DialogsOutlet() {
  const { active, clear } = useDialogsContext();

  if (!active) return null;

  if (active.kind === "confirm") {
    return (
      <ConfirmDialog
        open
        title={active.title}
        message={active.message}
        danger={active.danger}
        confirmText={active.confirmText}
        cancelText={active.cancelText}
        defaultAction={active.defaultAction}
        onCancel={() => {
          active.resolve(false);
          clear();
        }}
        onConfirm={() => {
          active.resolve(true);
          clear();
        }}
      />
    );
  }

  if (active.kind === "confirm_remember") {
    return (
      <ConfirmDialog
        open
        title={active.title}
        message={active.message}
        danger={active.danger}
        confirmText={active.confirmText}
        cancelText={active.cancelText}
        defaultAction={active.defaultAction}
        checkboxLabel={active.checkboxLabel}
        onCancel={() => {
          active.resolve({ confirmed: false, dontShowAgain: false });
          clear();
        }}
        onConfirm={(dontShowAgain) => {
          active.resolve({ confirmed: true, dontShowAgain });
          clear();
        }}
      />
    );
  }

  if (active.kind === "prompt") {
    return (
      <PromptDialog
        open
        title={active.title}
        label={active.label}
        description={active.description}
        initialValue={active.initialValue}
        placeholder={active.placeholder}
        multiline={active.multiline}
        inputType={active.inputType}
        confirmText={active.confirmText}
        cancelText={active.cancelText}
        validate={active.validate}
        onCancel={() => {
          active.resolve(null);
          clear();
        }}
        onConfirm={(value) => {
          active.resolve(value);
          clear();
        }}
      />
    );
  }

  return (
    <FormDialog
      open
      title={active.title}
      description={active.description}
      fields={active.fields}
      confirmText={active.confirmText}
      cancelText={active.cancelText}
      validate={active.validate}
      onCancel={() => {
        active.resolve(null);
        clear();
      }}
      onConfirm={(values) => {
        active.resolve(values);
        clear();
      }}
    />
  );
}
