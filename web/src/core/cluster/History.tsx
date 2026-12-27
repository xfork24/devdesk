// The timeline of a request, the latest part first. Earlier events are read when asked for, so
// a request that has asked its target for days opens as fast as any other.
import { useCallback, useState } from "react";
import type { Row } from "../../sdk/rpc-types";
import { useSnapshot } from "./live";
import { Moment, Reading, type Session } from "./parts";
import { errorText, eventText, knownError } from "./wording";

const PAGE = 50;

export function History({
  session,
  id,
  revision,
}: {
  session: Session;
  id: string;
  /** The timeline ends with this event. */
  revision: number;
}) {
  const { transport } = session;
  const [wanted, setWanted] = useState(PAGE);
  const load = useCallback(
    async (signal: AbortSignal) => {
      const events: Row[] = [];
      let cursor = Math.max(0, revision - wanted);
      const first = cursor;
      while (cursor < revision) {
        const page = (await transport.call(
          "events",
          { request_id: id, cursor },
          signal,
        )) as unknown as Row[];
        const fresh = page.filter((event) => event.revision > cursor);
        if (!fresh.length) break;
        events.push(...fresh);
        cursor = events[events.length - 1].revision;
      }
      return { events: events.reverse(), first };
    },
    [transport, id, revision, wanted],
  );
  const history = useSnapshot(load, 0);
  return (
    <Reading snapshot={history}>
      {({ events, first }) => (
        <>
          <ol className="cluster-events" reversed>
            {events.map((event) => (
              <li key={event.revision}>
                <Moment at={event.time_ms} />
                <span>
                  {eventText(event.type)}
                  {event.code &&
                    ` · ${knownError(event.code) ? errorText(event.code) : event.code}`}
                </span>
                {event.epoch > 0 && (
                  <small>
                    第 {event.epoch} 次领取 · {event.node} · 步骤 {event.step}
                  </small>
                )}
              </li>
            ))}
          </ol>
          {first > 0 && (
            <button type="button" onClick={() => setWanted(wanted + PAGE)}>
              更早的 {Math.min(first, PAGE)} 条
            </button>
          )}
        </>
      )}
    </Reading>
  );
}
