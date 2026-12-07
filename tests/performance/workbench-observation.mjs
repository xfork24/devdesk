// Installed only in benchmark browser contexts. Keep payloads out of the trace.
export function observeWorkbench() {
  const events = [];
  const record = (kind, start, duration = 0, fields = {}) => {
    if (events.length === 1024) events.shift();
    events.push({ kind, start, duration, ...fields });
  };
  const observe = (type, callback) => {
    if (PerformanceObserver.supportedEntryTypes.includes(type))
      new PerformanceObserver((list) =>
        list.getEntries().forEach(callback),
      ).observe({ type, buffered: true });
  };
  observe("resource", (entry) => {
    const url = new URL(entry.name);
    if (
      url.origin === location.origin &&
      (url.pathname.startsWith("/assets/") ||
        url.pathname.startsWith("/domain-assets/") ||
        ["/capabilities", "/session"].includes(url.pathname))
    )
      record("resource", entry.startTime, entry.duration, {
        path: url.pathname,
        transfer_bytes: entry.transferSize,
      });
  });
  observe("longtask", (entry) =>
    record("longtask", entry.startTime, entry.duration),
  );
  let fallback = false;
  new MutationObserver(() => {
    const visible = [...document.querySelectorAll('[role="status"]')].some(
      (node) =>
        node.textContent === "正在载入领域页面…" &&
        node.getClientRects().length > 0,
    );
    if (fallback !== visible) {
      fallback = visible;
      record(
        visible ? "domain-fallback-show" : "domain-fallback-hide",
        performance.now(),
      );
    }
  }).observe(document, { childList: true, subtree: true });

  const fetchFromPage = window.fetch;
  window.fetch = async function (input, init) {
    const response = await fetchFromPage.call(window, input, init);
    const requestId = response.headers.get("x-devdesk-request-id");
    if (requestId === null) return response;
    const readJson = response.json.bind(response);
    response.json = async () => {
      const started = performance.now();
      try {
        return await readJson();
      } finally {
        record("rpc-body-json", started, performance.now() - started, {
          request_id: requestId,
        });
      }
    };
    return response;
  };

  window.__devdeskWorkbenchObservation = (started, ended) => {
    const origin = performance.timeOrigin;
    return [
      ...performance.getEntriesByType("navigation").map((entry) => ({
        kind: "document",
        start: entry.startTime,
        duration: entry.domContentLoadedEventEnd,
      })),
      ...events,
    ]
      .filter(
        ({ start, duration }) =>
          start + origin + duration >= started && start + origin <= ended,
      )
      .map(({ start, ...event }) => ({
        ...event,
        start_ms: origin + start - started,
      }));
  };
}
