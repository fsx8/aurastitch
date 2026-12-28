import type { AuraProjectV1, ProjectStateResponse } from "../../../app/types";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import type { LiveTone } from "../stage/liveTone";
import type { AlignmentStatus } from "../status/alignmentStatus";

/** What the column of a group works with. */
export type GroupProps = {
  projectState: ProjectStateResponse;
  /** The blank project; null until it is read. */
  defaults: AuraProjectV1 | null;
  status: AlignmentStatus;
  commits: EditorCommits;
  tone: LiveTone;
  onAlign: () => void;
};
