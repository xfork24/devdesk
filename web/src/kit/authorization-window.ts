/**
 * Opened during the click, so browsers permit navigation after the asynchronous RPC. The page
 * also shows the address as a link, for browsers that block the window.
 */
export function reserveAuthorizationWindow() {
  let reserved: Window | null = null;
  try {
    reserved = window.open("about:blank", "_blank");
    if (reserved) reserved.opener = null;
  } catch {
    // Blocked: the link on the page still works.
  }
  return {
    /** Whether the official page opened. */
    open(url: string): boolean {
      try {
        if (!reserved) return false;
        reserved.location.href = url;
        return true;
      } catch {
        reserved?.close();
        return false;
      }
    },
    close() {
      reserved?.close();
    },
  };
}

/** The address, when it is HTTPS on one of the provider's own hosts. */
export function officialAddress(
  value: unknown,
  hosts: readonly string[],
): string | undefined {
  if (typeof value !== "string" || !URL.canParse(value)) return undefined;
  const url = new URL(value);
  return url.protocol === "https:" && hosts.includes(url.hostname)
    ? url.href
    : undefined;
}
