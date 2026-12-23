// The source context of catalog lists. Without a CatalogSource provider, as on a
// domain's own page, lists carry neither a badge nor a filter.
import {
  createContext,
  createElement,
  useContext,
  useSyncExternalStore,
} from "react";
import type { Row } from "../sdk/rpc-types";
import { SourceFilter } from "./catalog-filter";
import {
  matchesSource,
  sourceOf,
  type CatalogSourceContextValue,
} from "./catalog-source";

export const CatalogSource = createContext<
  CatalogSourceContextValue | undefined
>(undefined);

const CHANGED = "devdesk:catalog-source";

function read() {
  return typeof location === "undefined"
    ? ""
    : (new URLSearchParams(location.search).get("source") ?? "");
}

function subscribe(listener: () => void) {
  window.addEventListener(CHANGED, listener);
  window.addEventListener("popstate", listener);
  return () => {
    window.removeEventListener(CHANGED, listener);
    window.removeEventListener("popstate", listener);
  };
}

function choose(value: string) {
  const params = new URLSearchParams(location.search);
  if (value) params.set("source", value);
  else params.delete("source");
  history.replaceState(history.state, "", `?${params}`);
  window.dispatchEvent(new Event(CHANGED));
}

/** The records of the chosen source, how to tag each, and the control that chooses. */
export function useCatalogFilter(records: Row[]) {
  const context = useContext(CatalogSource);
  const chosen = useSyncExternalStore(subscribe, read, () => "");
  const keys = context
    ? [...context.packages.map(({ id }) => id), "core", "custom"]
    : [];
  const filter = keys.includes(chosen) ? chosen : "";
  const tagOf = (record: Row) =>
    context ? sourceOf(record, context) : undefined;
  const kept = filter
    ? records.filter((record) => matchesSource(tagOf(record)!, filter))
    : records;
  const bar = context
    ? createElement(SourceFilter, {
        packages: context.packages,
        filter,
        onChoose: choose,
      })
    : null;
  return { filter, tagOf, kept, bar };
}
