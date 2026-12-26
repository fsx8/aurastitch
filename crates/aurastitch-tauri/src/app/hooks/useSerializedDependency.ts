import React from "react";

export function useSerializedDependency<T>(value: T): string {
  return React.useMemo(() => JSON.stringify(value ?? null), [value]);
}
