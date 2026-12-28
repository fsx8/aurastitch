import React from "react";
import { Modal } from "../../components/dialogs/Modal";

import type { RecentFileEntry } from "../../app/types/project";

/** Open Recent dialog (File ▸ Open Recent): recent projects + recent files
 * (final home — the older AppUtilityDialogs module is retired). */
export function RecentProjectsDialog(props: {
  open: boolean;
  tr: (key: string) => string;
  recentProjects: string[];
  recentFiles: RecentFileEntry[];
  onClose: () => void;
  onOpenRecentProject: (path: string) => void | Promise<void>;
  onOpenRecentFile: (entry: RecentFileEntry) => void | Promise<void>;
}) {
  return (
    <Modal
      open={props.open}
      title={props.tr("Recent Projects")}
      width="min(820px, 100%)"
      onClose={props.onClose}
    >
      <div className="grid gap-4 md:grid-cols-2">
        <section className="as-panel-soft p-4">
          <div className="text-sm font-semibold">{props.tr("Projects")}</div>
          <div className="mt-3 flex flex-col gap-2">
            {props.recentProjects.length > 0 ? (
              props.recentProjects.map((path) => (
                <button
                  key={path}
                  onClick={() => void props.onOpenRecentProject(path)}
                  className="rounded-box border-base-300 bg-base-100 hover:border-primary/30 hover:bg-primary/5 border px-3 py-2 text-left text-sm shadow-sm transition"
                >
                  {path}
                </button>
              ))
            ) : (
              <div className="text-base-content/45 text-sm">{props.tr("(none)")}</div>
            )}
          </div>
        </section>

        <section className="as-panel-soft p-4">
          <div className="text-sm font-semibold">{props.tr("Files")}</div>
          <div className="mt-3 flex flex-col gap-2">
            {props.recentFiles.length > 0 ? (
              props.recentFiles.map((entry) => (
                <button
                  key={`${entry.kind}:${entry.path}`}
                  onClick={() => void props.onOpenRecentFile(entry)}
                  className="rounded-box border-base-300 bg-base-100 hover:border-primary/30 hover:bg-primary/5 border px-3 py-2 text-left text-sm shadow-sm transition"
                >
                  <div className="truncate">{entry.path}</div>
                  <div className="text-base-content/55 mt-1 text-xs">
                    {entry.kind.replace("_", " ")}
                  </div>
                </button>
              ))
            ) : (
              <div className="text-base-content/45 text-sm">{props.tr("(none)")}</div>
            )}
          </div>
        </section>
      </div>
    </Modal>
  );
}
