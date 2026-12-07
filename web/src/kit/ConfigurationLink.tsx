import { useContext } from "react";
import { displayText } from "../sdk/display-text";
import { ConfigurationScope } from "./configuration-scope";

export function ConfigurationLink({
  href,
  label,
}: {
  href?: string;
  label: string;
}) {
  const navigate = useContext(ConfigurationScope)?.navigateConfiguration;
  if (!href) return null;
  const title = displayText(label);
  return (
    <a
      className="configuration-jump"
      href={href}
      title={title}
      aria-label={title}
      onClick={(event) => {
        event.stopPropagation();
        if (
          navigate &&
          href.startsWith("?") &&
          !event.defaultPrevented &&
          event.button === 0 &&
          !event.metaKey &&
          !event.ctrlKey &&
          !event.shiftKey &&
          !event.altKey
        ) {
          event.preventDefault();
          navigate(href);
        }
      }}
    >
      <span aria-hidden="true">↗</span>
    </a>
  );
}
