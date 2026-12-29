export const MODEL_HARNESS_LABELS = {
  dsh: "DSH",
  pi: "Pi Harness",
  opencode: "OpenCode",
  mcode: "MCode",
  zcode: "ZCode",
} as const;

/** Harnesses whose models come with the account signed in on the official web page. */
export const ACCOUNT_HARNESS_LABELS = {
  codex: "Codex Harness",
  claude_code: "Claude Code",
} as const;

export function ollamaServiceAddress(value: string) {
  return value.trim().replace(/\/+$/, "").replace(/\/v1$/, "");
}

export function normalizeOllamaServiceAddress(value: string) {
  const address = ollamaServiceAddress(value);
  let url: URL;
  try {
    url = new URL(address);
  } catch {
    throw new Error("Ollama 服务地址无效");
  }
  if (
    address.length > 2048 ||
    !["http:", "https:"].includes(url.protocol) ||
    url.username ||
    url.password ||
    url.search ||
    url.hash ||
    url.pathname !== "/"
  ) {
    throw new Error(
      "请填写 HTTP/HTTPS 服务根地址，不包含凭据、查询参数或 API 路径",
    );
  }
  return url.origin;
}

export function isOllamaProvider(id: unknown) {
  return ["ollama", "pi-ollama", "opencode-ollama", "mcode-ollama"].some(
    (provider) => provider === id,
  );
}

/** A model of a signed-in account takes a reasoning effort; the Harness knows its capacity. */
export function isAccountProvider(
  id: unknown,
  providers: readonly { id: string; auth_kind: string }[],
) {
  return (
    id === "openai" ||
    providers.some((item) => item.id === id && item.auth_kind === "oauth")
  );
}

export function modelProviderLabel(provider: { id: string; label: string }) {
  return isOllamaProvider(provider.id) ? "本地 Ollama" : provider.label;
}
