import {
  Children,
  isValidElement,
  useSyncExternalStore,
  type OptionHTMLAttributes,
  type ReactNode,
  type SelectHTMLAttributes,
} from "react";

// Agent revisions a page has found archived. The page that reads a revision reports it
// through noteAgentRevision; the selects then hide it unless it is the selection.
const archived = new Set<string>();
const listeners = new Set<() => void>();

export function noteAgentRevision(revision: {
  id?: unknown;
  archived?: unknown;
}) {
  const id = revision.id;
  if (typeof id !== "string") return;
  const next = revision.archived === true;
  if (archived.has(id) === next) return;
  if (next) archived.add(id);
  else archived.delete(id);
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useHistoricalDiscussionAgents(): ReadonlySet<string> {
  return useSyncExternalStore(
    subscribe,
    () => archived,
    () => archived,
  );
}

export function discussionRoleOptions(
  children: ReactNode,
  selected: SelectHTMLAttributes<HTMLSelectElement>["value"],
  historical?: ReadonlySet<string>,
) {
  const labels = new Map<string, string>();
  const revisions = new Map<ReactNode, string>();
  const options = Children.toArray(children).filter((option) => {
    if (
      !isValidElement<OptionHTMLAttributes<HTMLOptionElement>>(option) ||
      option.type !== "option" ||
      typeof option.props.value !== "string"
    )
      return true;
    const revision = option.props.value;
    if (revision !== selected && historical?.has(revision)) return false;
    const label = Children.toArray(option.props.children);
    if (
      label.every(
        (part) => typeof part === "string" || typeof part === "number",
      )
    ) {
      labels.set(revision, label.join(""));
      revisions.set(option, revision);
    }
    return true;
  });
  // A historical session can select the predecessor of a packaged revision.
  // Show its exact selection when the two options would have the same label.
  const legacy = "builtin-agent-";
  const packaged = /^[a-z][a-z0-9-]*\.agent-/;
  const equivalentLegacy = new Map<string, string>();
  for (const [revision, label] of labels) {
    if (!packaged.test(revision)) continue;
    const predecessor = revision.replace(packaged, legacy);
    if (label === labels.get(predecessor)) {
      equivalentLegacy.set(revision, predecessor);
    }
  }
  const replaced = new Set(equivalentLegacy.values());
  return options.filter((option) => {
    const revision = revisions.get(option);
    if (!revision) return true;
    if (replaced.has(revision)) return selected === revision;
    const predecessor = equivalentLegacy.get(revision);
    return predecessor === undefined || selected !== predecessor;
  });
}
