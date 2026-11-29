// ESLint flat configuration for a domain package's UI (plan WS5 W-8, contract W1/W2/W5).
// Resolves plugins from the package's own node_modules so the SDK carries no npm dependencies.
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

async function loadFrom(packageDir, specifier) {
  const req = createRequire(resolve(packageDir, "package.json"));
  const mod = await import(pathToFileURL(req.resolve(specifier)).href);
  return mod.default ?? mod;
}

export async function createDomainEslintConfig({
  packageDir,
  entry = "entry.tsx",
}) {
  const [js, globals, reactHooks, reactRefresh, tseslint, prettier] =
    await Promise.all([
      loadFrom(packageDir, "@eslint/js"),
      loadFrom(packageDir, "globals"),
      loadFrom(packageDir, "eslint-plugin-react-hooks"),
      loadFrom(packageDir, "eslint-plugin-react-refresh"),
      loadFrom(packageDir, "typescript-eslint"),
      loadFrom(packageDir, "eslint-config-prettier"),
    ]);

  return tseslint.config(
    { ignores: ["dist/", "**/node_modules/"] },
    {
      extends: [js.configs.recommended, ...tseslint.configs.recommended],
      files: ["**/*.{ts,tsx}"],
      languageOptions: {
        ecmaVersion: 2022,
        globals: globals.browser,
      },
      plugins: {
        "react-hooks": reactHooks,
        "react-refresh": reactRefresh,
      },
      rules: {
        "@typescript-eslint/no-explicit-any": "error",
        "no-sequences": ["error", { allowInParentheses: false }],
        "@typescript-eslint/no-unused-vars": [
          "error",
          { argsIgnorePattern: "^_", varsIgnorePattern: "^_" },
        ],
        "no-empty": ["error", { allowEmptyCatch: true }],
        "react-hooks/rules-of-hooks": "error",
        "react-hooks/exhaustive-deps": "warn",
        "react-refresh/only-export-components": [
          "warn",
          { allowConstantExport: true },
        ],
        "no-restricted-imports": [
          "error",
          {
            patterns: [
              {
                group: ["**/web/src/**", "**/web/dist/**"],
                message: "领域 UI 只能通过 @devdesk/web-sdk 与 @devdesk/web-kit 访问核心",
              },
            ],
          },
        ],
        "no-restricted-globals": [
          "error",
          {
            name: "fetch",
            message: "经 useDomain() 的 request / invoke / shutdown 访问内核",
          },
          {
            name: "EventSource",
            message: "经 useDomain().events 订阅事件流",
          },
          {
            name: "location",
            message: "经 useDomain() 的 route / project / navigate 读写路由",
          },
          {
            name: "history",
            message: "经 useDomain() 的 route / project / navigate 读写路由",
          },
        ],
        "no-restricted-properties": [
          "error",
          {
            object: "window",
            property: "fetch",
            message: "经 useDomain() 的 request / invoke / shutdown 访问内核",
          },
          {
            object: "window",
            property: "EventSource",
            message: "经 useDomain().events 订阅事件流",
          },
          {
            object: "window",
            property: "location",
            message: "经 useDomain() 的 route / project / navigate 读写路由",
          },
          {
            object: "window",
            property: "history",
            message: "经 useDomain() 的 route / project / navigate 读写路由",
          },
        ],
      },
    },
    {
      files: [entry],
      rules: {
        // W1: every export of the entry module is a React component.
        "react-refresh/only-export-components": "error",
      },
    },
    prettier,
  );
}
