import type { ProjectStateResponse } from "./types";

/** What happens around `project_add_images`. With a policy there is no
 * question about the old alignment, and `added` decides what follows. Null
 * keeps the behaviour of the panel window. */
export type AddPhotosPolicy = { added: (state: ProjectStateResponse) => void } | null;
