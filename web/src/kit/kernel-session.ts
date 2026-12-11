export function exchangeKernelSession(token: string, signal: AbortSignal) {
  return fetch("/session", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ access_token: token }),
    redirect: "error",
    signal,
  });
}
