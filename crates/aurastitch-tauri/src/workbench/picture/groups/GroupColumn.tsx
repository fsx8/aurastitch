/** The column of one of the deeper groups. */

import { AlignmentColumn } from "./alignment/AlignmentColumn";
import { BlendingColumn } from "./blending/BlendingColumn";
import type { SettingsGroup } from "./changed";
import { ColourColumn } from "./colour/ColourColumn";
import type { GroupProps } from "./groupProps";
import { LensColumn } from "./lens/LensColumn";
import "./groups.css";

export function GroupColumn(
  props: GroupProps & { group: SettingsGroup; onAlignFresh: () => void },
) {
  switch (props.group) {
    case "colour":
      return <ColourColumn {...props} />;
    case "blending":
      return <BlendingColumn {...props} />;
    case "alignment":
      return <AlignmentColumn {...props} />;
    case "lens":
      return <LensColumn {...props} />;
  }
}

export function isSettingsGroup(group: string | null): group is SettingsGroup {
  return group === "colour" || group === "blending" || group === "alignment" || group === "lens";
}
