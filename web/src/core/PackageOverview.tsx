import { ActionButton } from "../sdk/ActionFeedback";
import {
  domainTitle,
  serviceViewOf,
  type DomainView,
} from "./workbench-domain";

/** The platform's home of a package that offers business services: what the
 * package is and the services it offers, each opening its own standard page. */
export function PackageOverview({
  domain,
  open,
}: {
  domain: DomainView;
  open: (view: string) => void;
}) {
  const businesses = domain.businesses ?? [];
  return (
    <section className="panel" aria-label="领域包概览">
      <h2>{domainTitle(domain)}</h2>
      <p>
        领域包 {domain.id} · 版本 {domain.version}
      </p>
      {domain.description && <p>{domain.description}</p>}
      <h3>领域服务</h3>
      {businesses.length ? (
        <ul>
          {businesses.flatMap((business) =>
            business.services.map((service) => (
              <li key={serviceViewOf(service)}>
                <ActionButton onClick={() => open(serviceViewOf(service))}>
                  {service.title ?? business.title ?? service.id}
                </ActionButton>{" "}
                <small>
                  {service.id} · v{service.version}
                </small>
              </li>
            )),
          )}
        </ul>
      ) : (
        <p>该领域包没有对外的业务服务。</p>
      )}
    </section>
  );
}
