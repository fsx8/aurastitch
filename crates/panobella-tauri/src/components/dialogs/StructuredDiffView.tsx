import React from "react";

export function StructuredDiffView(props: {
  title?: string;
  emptyLabel?: string;
  diffs: { field_path: string; before?: unknown; after?: unknown }[];
}) {
  return (
    <div>
      <div className="text-sm font-semibold">{props.title ?? "Structured diff"}</div>
      {props.diffs.length === 0 ? (
        <div className="text-base-content/60 mt-2 text-sm">
          {props.emptyLabel ?? "(no changes)"}
        </div>
      ) : (
        <div className="mt-3 flex flex-col gap-2">
          {props.diffs.map((diff, index) => (
            <div
              key={`${diff.field_path}:${index}`}
              className="rounded-box border-base-300 bg-base-100 border p-3"
            >
              <div className="font-mono text-xs font-semibold">{diff.field_path}</div>
              <div className="mt-2 grid gap-3 text-xs md:grid-cols-2">
                <div>
                  <div className="text-base-content/60 mb-1">Before</div>
                  <pre className="bg-base-200 rounded-lg p-2 whitespace-pre-wrap">
                    {JSON.stringify(diff.before ?? null, null, 2)}
                  </pre>
                </div>
                <div>
                  <div className="text-base-content/60 mb-1">After</div>
                  <pre className="bg-base-200 rounded-lg p-2 whitespace-pre-wrap">
                    {JSON.stringify(diff.after ?? null, null, 2)}
                  </pre>
                </div>
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
