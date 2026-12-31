import { existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { defineConfig, loadEnv } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { pdfJsCMapsPlugin } from "../ui/vite/pdfJsCMapsPlugin.js";

const desktopRequire = createRequire(import.meta.url);

function resolveInstalledPackageRoot(packageName: string): string {
  return dirname(desktopRequire.resolve(`${packageName}/package.json`));
}

function readProductVersion(repoRoot: string): string {
  const versionPath = resolve(repoRoot, "VERSION");
  try {
    const raw = readFileSync(versionPath, "utf8").trim();
    return raw || "4.3.0";
  } catch {
    return "4.3.0";
  }
}

export const desktopRendererDependencyAliases = {
  react: resolveInstalledPackageRoot("react"),
  "react-dom": resolveInstalledPackageRoot("react-dom"),
  "lucide-react": resolveInstalledPackageRoot("lucide-react"),
} as const;

function stripDevCspSourcesPlugin(mode: string) {
  return {
    name: "nibi:strip-dev-csp-sources",
    transformIndexHtml(html: string) {
      if (mode !== "production") return html;
      return html.replace(
        /(<meta[^>]+http-equiv="Content-Security-Policy"[^>]+content=")([^"]+)("[^>]*>)/i,
        (_full, prefix: string, csp: string, suffix: string) => {
          const tightened = csp.replace(
            /\b(default-src|script-src|style-src)\s+([^;"]+)/giu,
            (directive: string) =>
              directive
                .replace(/\s+http:\/\/127\.0\.0\.1:\*/gu, "")
                .replace(/\s+http:\/\/localhost:\*/gu, ""),
          );
          return `${prefix}${tightened}${suffix}`;
        },
      );
    },
  };
}

export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, "../..", "");
  const repoRoot = resolve(import.meta.dirname, "../..");
  const appVersion = readProductVersion(repoRoot);
  const buildCommitId = (process.env.GITHUB_SHA ?? env.NIBI_BUILD_COMMIT_ID ?? "local").slice(
    0,
    12,
  );
  const buildTime = new Date().toISOString();
  const nibiEnv = (env.NIBI_ENV ?? process.env.NIBI_ENV ?? "production").trim().toLowerCase() ===
    "test"
    ? "test"
    : "production";
  const nibiEndpointOrigin = (
    env.NIBI_BASE_URL ??
    env.NIBI_ENDPOINT_ORIGIN ??
    process.env.NIBI_BASE_URL ??
    ""
  ).trim();
  const hoistedD3Path = resolve(import.meta.dirname, "../../node_modules/d3-path/src/index.js");
  const hoistedReglPath = [
    resolve(import.meta.dirname, "../../node_modules/regl/dist/regl.js"),
    resolve(import.meta.dirname, "../../node_modules/regl/dist/regl.min.js"),
    resolve(import.meta.dirname, "../../node_modules/regl/regl.js"),
    resolve(import.meta.dirname, "../ui/node_modules/regl/dist/regl.js"),
    resolve(import.meta.dirname, "../ui/node_modules/regl/regl.js"),
  ].find((candidate) => existsSync(candidate));

  return {
    root: "src/renderer",
    plugins: [stripDevCspSourcesPlugin(mode), pdfJsCMapsPlugin(), react(), tailwindcss()],
    resolve: {
      alias: {
        "@": resolve(import.meta.dirname, "../ui/src"),
        ...desktopRendererDependencyAliases,
        ...(existsSync(hoistedD3Path) ? { "d3-path": hoistedD3Path } : {}),
        ...(hoistedReglPath ? { regl: hoistedReglPath } : {}),
      },
      dedupe: ["react", "react-dom", "lucide-react"],
    },
    server: { port: 5174, strictPort: true },
    define: {
      __NIBI_VERSION__: JSON.stringify(appVersion),
      __NIBI_MIN_COMPATIBLE_VERSION__: JSON.stringify(appVersion),
      __NIBI_COMMIT__: JSON.stringify(buildCommitId),
      __NIBI_BUILD_TIME__: JSON.stringify(buildTime),
      __NIBI_ENV__: JSON.stringify(nibiEnv),
      __NIBI_PRODUCT_FLAVOR__: JSON.stringify("NIBI"),
      __NIBI_ARMS_RUM_ENDPOINT__: JSON.stringify(""),
      __NIBI_TELEMETRY_REPORT_ENDPOINT__: JSON.stringify(""),
      __NIBI_AUTO_UPDATE_ENABLED__: JSON.stringify(true),
      __NIBI_LOCAL_DEVELOPMENT_RUNTIME__: JSON.stringify(mode !== "production"),
      "import.meta.env.VITE_NIBI_BASE_URL": JSON.stringify(nibiEndpointOrigin),
      "import.meta.env.VITE_NIBI_ENDPOINT_ORIGIN": JSON.stringify(nibiEndpointOrigin),
      "import.meta.env.VITE_CODING_PLAN_WEBVIEW_ORIGIN": JSON.stringify(""),
      "import.meta.env.VITE_REWARDS_WEBVIEW_ORIGIN": JSON.stringify(""),
      "import.meta.env.VITE_NIBI_E2E_STORE_BRIDGE": JSON.stringify(""),
    },
    base: "./",
    worker: {
      rollupOptions: {
        treeshake: false,
      },
    },
    build: {
      outDir: "../../out/renderer",
      emptyOutDir: true,
      modulePreload: false,
      sourcemap: mode === "production" ? "hidden" : true,
      rolldownOptions: {
        input: {
          index: resolve(import.meta.dirname, "src/renderer/index.html"),
          "resource-manager": resolve(import.meta.dirname, "src/renderer/resource-manager.html"),
          "cua-permission-panel": resolve(
            import.meta.dirname,
            "src/renderer/cua-permission-panel.html",
          ),
          "workspace-open-confirm": resolve(
            import.meta.dirname,
            "src/renderer/workspace-open-confirm.html",
          ),
          "plugin-sandbox": resolve(import.meta.dirname, "src/renderer/plugin-sandbox.html"),
        },
        output: {
          codeSplitting: {
            minSize: 20_000,
            groups: [
              {
                name: "initial-vendor",
                priority: 100,
                tags: ["$initial"],
                test: new RegExp(
                  `(?:[\\\\/]node_modules[\\\\/]|preload-helper|${String.fromCharCode(0)}vite[\\\\/])`,
                ),
              },
              {
                name: "i18n-zh-CN",
                priority: 40,
                test: /[\\/]ui[\\/]src[\\/]i18n[\\/]locales[\\/]zh-CN\.ts$/,
              },
              {
                name: "i18n-en-US",
                priority: 40,
                test: /[\\/]ui[\\/]src[\\/]i18n[\\/]locales[\\/]en-US\.ts$/,
              },
              {
                name: "vendor-react",
                priority: 30,
                test: /[\\/]node_modules[\\/](?:react|react-dom|scheduler|react-intl|@formatjs|zustand)[\\/]/,
              },
              {
                name: "vendor-ui",
                priority: 25,
                test: /[\\/]node_modules[\\/](?:@radix-ui|radix-ui|cmdk|sonner|vaul|react-resizable-panels)[\\/]/,
              },
              {
                name: "vendor-math",
                priority: 20,
                test: /[\\/]node_modules[\\/](?:katex|@streamdown[\\/]math)[\\/]/,
              },
              {
                name: "vendor-xterm",
                priority: 20,
                test: /[\\/]node_modules[\\/]@xterm[\\/]/,
              },
              {
                name: "vendor-pdf",
                priority: 20,
                test: /[\\/]node_modules[\\/](?:pdfjs-dist|react-pdf)[\\/]/,
              },
              {
                name: "vendor-office",
                priority: 20,
                test: /[\\/]node_modules[\\/](?:docx-preview|@extend-ai[\\/]react-docx|@extend-ai[\\/]react-xlsx|@aiden0z[\\/]pptx-renderer)[\\/]/,
              },
              {
                name: "vendor-d3",
                priority: 22,
                test: /[\\/]node_modules[\\/]d3-[^\\/]+[\\/]/,
              },
              {
                name: "vendor-charts",
                priority: 20,
                test: /[\\/]node_modules[\\/]recharts[\\/]/,
              },
              {
                name: "vendor-xyflow",
                priority: 20,
                test: /[\\/]node_modules[\\/]@xyflow[\\/]/,
              },
              {
                name: "vendor-mermaid",
                priority: 20,
                test: /[\\/]node_modules[\\/]mermaid[\\/]/,
              },
              {
                name: "vendor-diffs",
                priority: 20,
                test: /[\\/]node_modules[\\/]@pierre[\\/]diffs[\\/]/,
              },
              {
                name: "vendor-pinyin",
                priority: 20,
                test: /[\\/]node_modules[\\/]pinyin-pro[\\/]/,
              },
              {
                name: "vendor-qrcode",
                priority: 20,
                test: /[\\/]node_modules[\\/]qrcode[\\/]/,
              },
              {
                name: "vendor-lexical",
                priority: 20,
                test: /[\\/]node_modules[\\/](?:lexical|@lexical)[\\/]/,
              },
              {
                name: "vendor-shiki-core",
                priority: 20,
                test: /[\\/]node_modules[\\/]@shikijs[\\/](?:core|engine-javascript|engine-oniguruma|types|transformers|vscode-textmate)[\\/]/,
              },
            ],
          },
        },
      },
    },
  };
});
