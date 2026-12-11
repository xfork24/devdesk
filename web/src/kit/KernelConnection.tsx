import { displayText } from "../sdk/display-text";
import { normalizeKernelAddress } from "../kit/kernel-address";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { useActionFeedback } from "../sdk/action-feedback";
import { FormEvent, useEffect, useRef, useState } from "react";

const addressKey = "devdesk:v1:kernel-address";

function initialAddress() {
  try {
    return normalizeKernelAddress(
      localStorage.getItem(addressKey) || window.location.origin,
    );
  } catch {
    return window.location.origin === "null"
      ? "http://127.0.0.1:4317"
      : window.location.origin;
  }
}

function discoverKernel(origin: string, signal: AbortSignal) {
  return new Promise<void>((resolve, reject) => {
    const frame = document.querySelector<HTMLIFrameElement>(
      "#devdesk-connection-probe",
    );
    let port: MessagePort | undefined;
    function finish(error?: string) {
      signal.removeEventListener("abort", abort);
      frame?.removeEventListener("load", connect);
      port?.close();
      if (error) reject(new Error(error));
      else resolve();
    }
    function abort() {
      finish("无法连接内核，请确认地址、网络和内核是否已启动。");
    }
    function connect() {
      port?.close();
      const channel = new MessageChannel();
      port = channel.port1;
      port.onmessage = ({ data }) => {
        if (!data) abort();
        else if (!data.connected || !data.product)
          finish("该地址未返回 DevDesk 内核信息，请确认地址或更新内核。");
        else if (!data.compatible)
          finish("该内核的协议版本不兼容，请更新后重试。");
        else finish();
      };
      frame?.contentWindow?.postMessage(origin, "*", [channel.port2]);
    }
    if (signal.aborted || !frame) {
      abort();
      return;
    }
    signal.addEventListener("abort", abort, { once: true });
    frame.addEventListener("load", connect, { once: true });
    connect();
  });
}

export function KernelConnection() {
  const {
    error,
    setError,
    capture: captureFeedback,
    beginFeedback,
    endFeedback,
  } = useActionFeedback();

  const [address, setAddress] = useState(initialAddress);
  const [busy, setBusy] = useState(false);

  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), []);

  async function connect(event: FormEvent) {
    captureFeedback();

    event.preventDefault();
    setError("");
    const controller = new AbortController();
    request.current = controller;
    beginFeedback();
    setBusy(true);
    try {
      const origin = normalizeKernelAddress(address);
      await discoverKernel(
        origin,
        AbortSignal.any([controller.signal, AbortSignal.timeout(8000)]),
      );
      try {
        localStorage.setItem(addressKey, origin);
      } catch {
        // Connecting also works when browser storage is unavailable.
      }
      // Load the target's client and session together. Project IDs, RPC,
      // artifacts and SSE remain scoped to that kernel's origin.
      window.location.assign(`${origin}/?view=settings`);
    } catch (failure) {
      if (!controller.signal.aborted)
        setError(
          failure instanceof Error ? failure.message : "连接失败，请重试。",
        );
    } finally {
      endFeedback();
      if (!controller.signal.aborted) setBusy(false);
    }
  }

  return (
    <section className="kernel-connection" aria-label="内核连接">
      <h3>连接内核</h3>
      <p className="muted">
        当前内核：<code>{displayText(window.location.origin)}</code>
      </p>
      <ActionForm onSubmit={connect} noValidate>
        <label>
          内核地址
          <input
            type="url"
            inputMode="url"
            autoComplete="url"
            placeholder="http://192.168.1.10:4317"
            value={address}
            onChange={(event) => {
              captureFeedback();
              return setAddress(event.target.value);
            }}
            disabled={busy}
            required
          />
        </label>
        <ActionButton className="primary" disabled={busy}>
          {displayText(busy ? "正在连接…" : "连接内核")}
        </ActionButton>
      </ActionForm>
      <p className="muted">
        连接后打开目标内核的工作台，使用该内核的数据与配置。
      </p>
      {error && (
        <p className="error" role="alert">
          {displayText(error)}
        </p>
      )}
    </section>
  );
}

export function exchangeKernelSession(token: string, signal: AbortSignal) {
  return fetch("/session", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ access_token: token }),
    redirect: "error",
    signal,
  });
}

export function KernelAuthentication({
  authenticated,
}: {
  authenticated: (token: string) => Promise<void>;
}) {
  const {
    error,
    setError,
    capture: captureFeedback,
    beginFeedback,
    endFeedback,
  } = useActionFeedback();

  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);

  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), []);

  async function login(event: FormEvent) {
    captureFeedback();

    event.preventDefault();
    beginFeedback();
    setBusy(true);
    setError("");
    const controller = new AbortController();
    request.current = controller;
    try {
      const provided = token.trim();
      const response = await exchangeKernelSession(
        provided,
        AbortSignal.any([controller.signal, AbortSignal.timeout(10000)]),
      );
      if (!response.ok) {
        throw new Error(
          response.status === 401
            ? "连接密钥不正确，请重试。"
            : response.status === 429
              ? "失败尝试过多，请稍后重试。"
              : "内核认证失败，请重试。",
        );
      }
      setToken("");
      await authenticated(provided);
    } catch (failure) {
      if (!controller.signal.aborted)
        setError(
          failure instanceof Error ? failure.message : "无法连接内核，请重试。",
        );
    } finally {
      endFeedback();
      if (!controller.signal.aborted) setBusy(false);
    }
  }

  return (
    <section aria-label="内核认证">
      <h1>连接内核</h1>
      <p>
        请输入内核启动器私有文件中的本机密钥，或管理员提供的连接密钥。当前内核为{" "}
        <code>{displayText(window.location.origin)}</code>
      </p>
      <ActionForm onSubmit={login}>
        <label>
          连接密钥
          <input
            type="password"
            autoComplete="off"
            value={token}
            onChange={(event) => {
              captureFeedback();
              return setToken(event.target.value);
            }}
            disabled={busy}
            maxLength={512}
            required
          />
        </label>
        <ActionButton className="primary" disabled={busy}>
          {displayText(busy ? "正在验证…" : "验证并连接")}
        </ActionButton>
      </ActionForm>
      {error && (
        <p className="error" role="alert">
          {displayText(error)}
        </p>
      )}
    </section>
  );
}
