import type { I18nVars } from "../../../../i18n";
export type RequestFieldOptions = {
  title: string;
  label: string;
  initialValue?: string;
  placeholder?: string;
  confirmText?: string;
  validate?: (value: string) => string | null;
};

export type TrFn = (key: string, vars?: I18nVars) => string;
