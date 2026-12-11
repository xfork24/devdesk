// Runs with an opaque origin and receives discovery requests from its parent.
addEventListener("message", async (event) => {
  const port = event.ports[0];
  if (parent === window || event.source !== parent || !port) return;
  try {
    const target = new URL(event.data);
    if (
      !["http:", "https:"].includes(target.protocol) ||
      target.origin !== event.data
    )
      throw new Error();
    const response = await fetch(target.origin + "/connection", {
      credentials: "omit",
      redirect: "error",
      cache: "no-store",
      signal: AbortSignal.timeout(6000),
    });
    const info = await response.json().catch(() => null);
    port.postMessage({
      connected: response.ok,
      product: info?.product === "devdesk",
      compatible: info?.protocol_version === 1,
    });
  } catch {
    port.postMessage(null);
  } finally {
    port.close();
  }
});
