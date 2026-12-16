import { useState } from "react";

export function useRetainedReading<T>(
  scope: string,
  value: T | undefined,
  loading: boolean,
) {
  const [last, setLast] = useState({ scope, value });
  const sameScope = last.scope === scope;
  if (!sameScope || (!loading && last.value !== value))
    setLast({ scope, value });
  return value ?? (sameScope && loading ? last.value : undefined);
}
