import type { TranslateFn } from "../../i18n";

export function ManagedPreferencesNotice(props: {
  anyManagedPreference: boolean;
  managedDefaultsPath: string | null | undefined;
  managedDefaultsWarnings: string[];
  tr: TranslateFn;
}) {
  if (!props.anyManagedPreference) return null;

  return (
    <div className="rounded-box border-warning/30 bg-warning/10 text-warning border p-2 text-[11px]">
      {props.tr("Some preferences are managed by your admin.")}
      {props.managedDefaultsPath ? (
        <div className="mt-1.5">
          {props.tr("Managed defaults: {path}", { path: props.managedDefaultsPath })}
        </div>
      ) : null}
      {props.managedDefaultsWarnings.length > 0 ? (
        <div className="mt-1.5 grid gap-1">
          {props.managedDefaultsWarnings.map((warning, index) => (
            <div key={`${index}-${warning}`}>{warning}</div>
          ))}
        </div>
      ) : null}
    </div>
  );
}
