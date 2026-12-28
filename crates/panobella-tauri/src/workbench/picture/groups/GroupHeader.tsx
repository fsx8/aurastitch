/** Says at the top of a group what was decided, what the user changed, and
 * takes that back in one undo step. */

import type { PanobellaProjectV1 } from "../../../app/types";
import { useTr } from "../../../i18n";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { groupChanges, type SettingsGroup } from "./changed";

export function GroupHeader(props: {
  group: SettingsGroup;
  project: PanobellaProjectV1;
  defaults: PanobellaProjectV1 | null;
  commits: EditorCommits;
  /** What the program does by itself. */
  automatic: string;
}) {
  const tr = useTr();
  const { changes, back } = groupChanges(props.group, props.project, props.defaults);
  const changed = changes.length > 0;
  return (
    <section className="pw-sec pw-auto" data-changed={changed ? "" : undefined}>
      <h2>
        {changed ? tr("Changed by you") : tr("Automatic")}
        {back.length > 0 ? (
          <button
            type="button"
            className="pw-link"
            onClick={(event) => {
              // The button goes away with the changes.
              event.currentTarget
                .closest(".pw-column")
                ?.querySelector<HTMLElement>(".pw-column-head button")
                ?.focus();
              void props.commits.batch(back);
            }}
          >
            {tr("Back to automatic")}
          </button>
        ) : null}
      </h2>
      <p>{changed ? changes.map(({ name }) => tr(name)).join(", ") : props.automatic}</p>
    </section>
  );
}
