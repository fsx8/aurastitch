export type TrFn = (
  key: string,
  vars?: Record<string, string | number | boolean | null | undefined>,
) => string;

export type PromptFieldOptions = {
  title: string;
  label: string;
  description?: string | null;
  initialValue?: string;
  placeholder?: string;
  confirmText?: string;
  validate?: (value: string) => string | null;
};
