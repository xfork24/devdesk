type Target = { sdk: number; kit?: string };

// SDK is a protocol generation. Kit is the minimum release whose named
// exports the package expects. Accept older minors, never a newer minimum.
export function webTargetProblem({ sdk, kit }: Target, current: string) {
  if (sdk !== 1) return `需要 Web SDK ${sdk}，当前为 1。`;
  if (kit === undefined) return "";
  const [major, minor] = current.split(".").map(Number);
  const [requiredMajor, requiredMinor] = kit.split(".").map(Number);
  if (
    !/^\d+\.\d+$/.test(kit) ||
    requiredMajor !== major ||
    !(requiredMinor <= minor)
  )
    return `需要同主版本的 Web Kit ${kit} 或更高次版本，当前为 ${major}.${minor}。`;
  return "";
}

export function pageExport(module: Record<string, unknown>, name: string) {
  if (!Object.hasOwn(module, name) || typeof module[name] !== "function")
    throw new Error(`领域页面入口无效，缺少组件导出 ${name}。`);
  return module[name];
}

// Static ESM imports are linked before the package can run. Keep the original
// browser diagnostic for module URL and export name even on unrecognized engines.
export function pageLoadProblem(error: unknown) {
  const reason = error instanceof Error ? error.message : String(error);
  return /does not provide an export|not found in module|ambiguous indirect export/i.test(
    reason,
  )
    ? "页面依赖的模块缺少导出，请核对 Web SDK、Web Kit 和领域包版本。" + reason
    : reason;
}
