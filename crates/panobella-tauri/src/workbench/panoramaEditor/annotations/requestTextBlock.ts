type FormDialogs = {
  form: (opts: {
    title: string;
    confirmText?: string;
    fields: Array<{
      id: string;
      label: string;
      type: "textarea";
      initialValue: string;
      placeholder?: string;
      validate?: (value: string) => string | null;
    }>;
  }) => Promise<Record<string, string> | null>;
};

export async function requestTextBlock(
  dialogs: FormDialogs,
  opts: {
    title: string;
    label: string;
    initialValue?: string;
    placeholder?: string;
    confirmText?: string;
    validate?: (value: string) => string | null;
  },
) {
  const values = await dialogs.form({
    title: opts.title,
    confirmText: opts.confirmText,
    fields: [
      {
        id: "value",
        label: opts.label,
        type: "textarea",
        initialValue: opts.initialValue ?? "",
        placeholder: opts.placeholder,
        validate: opts.validate ? (value) => opts.validate!(value) : undefined,
      },
    ],
  });
  return values ? (values.value ?? "") : null;
}
