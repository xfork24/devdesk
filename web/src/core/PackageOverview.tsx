import { ActionButton } from "../sdk/ActionFeedback";
import "../kit/business-directory.css";
import {
  domainTitle,
  type businessServices,
  type DomainView,
} from "./workbench-domain";

/** The package name opens the same services as its sidebar. */
export function PackageOverview({
  domain,
  services,
  open,
}: {
  domain: DomainView;
  services: ReturnType<typeof businessServices>;
  open: (view: string) => void;
}) {
  return (
    <section aria-label="领域包概览">
      <div className="page-heading">
        <div>
          <h1>{domainTitle(domain)}</h1>
          {domain.description && <p>{domain.description}</p>}
        </div>
        <small className="muted">v{domain.version}</small>
      </div>
      <section className="business-overview">
        <h2>
          已接入服务<span>{services.length}</span>
        </h2>
        {services.map(({ view, title, id, version }) => (
          <article className="business-entry" key={view}>
            <div className="business-card-copy">
              <h3>{title}</h3>
              <p>
                {id} · v{version}
              </p>
            </div>
            <ActionButton
              aria-label={"进入" + title}
              onClick={() => open(view)}
            >
              进入服务<span aria-hidden="true">→</span>
            </ActionButton>
          </article>
        ))}
      </section>
    </section>
  );
}
