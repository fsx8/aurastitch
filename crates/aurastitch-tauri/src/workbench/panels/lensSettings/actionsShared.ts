import type {
  LensProfileV1,
  ProjectStateResponse,
} from "../../../app/types";
import type { PromptFieldOptions, TrFn } from "./types";

export type RequestSingleField = (options: PromptFieldOptions) => Promise<string | null>;

export type ConfirmDialogs = {
  confirm: (options: {
    title: string;
    message: string;
    confirmText: string;
    cancelText: string;
    defaultAction: "confirm" | "cancel";
    danger?: boolean;
  }) => Promise<boolean>;
};

export type LensProfilesActionBase = {
  tr: TrFn;
  dialogs: ConfirmDialogs;
  requestSingleField: RequestSingleField;
  onUpdateState: (state: ProjectStateResponse) => void;
  onError: (message: string | null) => void;
};

export function profileDisplayName(profile: LensProfileV1 | null) {
  if (!profile) return "";
  return String(profile.name ?? profile.id);
}

export { errorMessage } from "../../../lib/errors";
