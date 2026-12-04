import { displayText } from "../sdk/display-text";
import type { PermissionCatalog } from "./permission-resources-state";

type Props = {
  catalog: PermissionCatalog;
  profileId?: string;
};

export function PermissionProfileHistory({ catalog, profileId }: Props) {
  const profile = catalog.profiles.find((p) => p.id === profileId);
  if (!profile) return null;
  const versions = catalog.profiles
    .filter((p) => p.identity === profile.identity)
    .sort((a, b) => b.version - a.version);
  return (
    <details>
      <summary>权限修订与来源历史</summary>
      {versions.map((version) => (
        <div key={version.id} className="permission-history-entry">
          <strong>
            {displayText(version.name)} · v{version.version}
          </strong>
          <span>{displayText(version.id)}</span>
          <pre>
            {displayText(
              JSON.stringify(
                catalog.origins
                  .filter((origin) => origin.definition_id === version.id)
                  .map((origin) => origin.data),
                null,
                2,
              ),
            )}
          </pre>
        </div>
      ))}
    </details>
  );
}
