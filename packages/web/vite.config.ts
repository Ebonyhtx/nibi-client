import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig, loadEnv } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { pdfJsCMapsPlugin } from "../ui/vite/pdfJsCMapsPlugin.js";
import { thirdPartyNoticesVitePlugin } from "../../scripts/third-party-notices.mjs";
import { releaseJsonPlugin, resolveRemoteFrontendVersion } from "./vite/remoteFrontendVersion.mjs";
// Bugfix: Vite 配置在 Node 加载期执行，不能导入 @nibi/shared 根入口。
// 根入口包含 NodeNext 风格的源码 re-export，Node 会按真实文件查找 .js 并在 bootstrap 阶段失败。
import { resolveRuntimeNibiEndpointOrigin } from "@nibi/shared/nibiEndpoint";

const HERE = fileURLToPath(new URL(".", import.meta.url));
const REPO_ROOT = resolve(HERE, "../..");
const { version } = JSON.parse(readFileSync(resolve(REPO_ROOT, "package.json"), "utf-8")) as {
  version: string;
};
const minCompatibleVersion = version;

function resolveNibiEnv(value: string | undefined): "test" | "production" {
  return value?.trim().toLowerCase() === "production" ? "production" : "test";
}

export default defineConfig(({ mode }) => {
  // `.env*` 只提供链接常量；当前产品环境由启动脚本或 CI 注入 NIBI_ENV。
  // 启动脚本通过 process.env 显式选择 test/production；它必须优先于 .env 文件，
  // 否则 share:test 可能被 mode 的旧配置误解析到错误 endpoint。
  const env = { ...loadEnv(mode, REPO_ROOT, ""), ...process.env };
  const nibiEnv = resolveNibiEnv(env.NIBI_ENV);
  const remoteFrontendVersion = resolveRemoteFrontendVersion(
    version,
    env.WEB_REMOTE_FRONTEND_VERSION,
  );
  const endpointEnv = {
    ...env,
    NIBI_ENV: nibiEnv,
  };
  const nibiEndpointOrigin = resolveRuntimeNibiEndpointOrigin(endpointEnv);
  // 手机远控的部署前缀必须走环境变量：Git Bash 会把 `--base=/remote/v4/` 这类 POSIX 参数
  // 改写成 `C:/Program Files/Git/remote/v4/`，产物里的资源路径会全部 404（4.1.1 踩过）。
  // 环境变量不经过 MSYS 路径转换，`pnpm build:web-remote` 会设置它。
  const webBase = env.NIBI_WEB_BASE?.trim();

  return {
    ...(webBase ? { base: webBase } : {}),
    plugins: [
      pdfJsCMapsPlugin(),
      react(),
      tailwindcss(),
      thirdPartyNoticesVitePlugin(),
      releaseJsonPlugin({
        surface: "web-remote",
        version: remoteFrontendVersion,
        environment: nibiEnv,
        commit: env.NIBI_COMMIT,
      }),
    ],
    resolve: {
      alias: [
        // 修复 UI 组件库中的 @ 别名解析失败。
        // 问题原因：packages/ui 的源码直接被 web 应用交给 Vite 打包，但 web 自己没声明 @ -> packages/ui/src，
        // 所以像 "@/components/lib/utils" 这类导入会在运行时构建阶段报找不到模块。
        // 这里把别名补到消费方 Vite 配置里，保持现有组件源码不动，影响面最小。
        { find: "@", replacement: resolve(import.meta.dirname, "../ui/src") },
        // Recharts 依赖 d3-shape@3.x，后者需要 d3-path 的 Path 导出。
        // hoisted node_modules 可能把 d3-shape 旁边的旧 d3-path@1.x 暴露给 Vite 预构建，
        // 导致桌面/Web dev 都在依赖优化阶段失败；显式指向根部 3.x 入口以固定解析边界。
        {
          find: "d3-path",
          replacement: resolve(import.meta.dirname, "../../node_modules/d3-path/src/index.js"),
        },
        // pdf.js 默认构建在主线程和 Worker 里直接调用 URL.parse（Chrome 126）与
        // Promise.withResolvers（Chrome 119）。Chrome/Edge 111–125 打开字符串 URL 的 PDF 时，
        // getUrlProp() 抛 TypeError，会话区域崩溃；Worker 是独立全局，main.tsx 的 polyfill 进不去。
        // 只在 Web 换成同版本 legacy 构建，它的主线程与 Worker 文件各自带 core-js polyfill。
        // 必须用正则精确匹配：字符串键按前缀匹配，会把 worker 子路径也改写错。
        { find: /^pdfjs-dist$/, replacement: "pdfjs-dist/legacy/build/pdf.mjs" },
        {
          find: /^pdfjs-dist\/build\/pdf\.worker\.min\.mjs(?=$|\?)/,
          replacement: "pdfjs-dist/legacy/build/pdf.worker.min.mjs",
        },
      ],
    },
    server: {
      port: 5173,
      proxy: {
        // Web 登录本地调试时，OAuth token 交换必须先命中线上同源接口。
        // 该专用代理放在 `/api` 通配代理之前，避免被转发到本地 server 导致 404。
        "/api/v1/oauth/token": {
          target: nibiEndpointOrigin,
          changeOrigin: true,
          secure: true,
        },
        "/api/v1/remote": {
          target: nibiEndpointOrigin,
          changeOrigin: true,
          secure: true,
          ws: true,
        },
        // 将 /ws 和 /api 请求代理到 server（默认 3030 端口）
        "/ws": { target: "ws://localhost:3030", ws: true },
        "/api": { target: "http://localhost:3030" },
      },
    },
    optimizeDeps: {
      // 修复：在依赖预构建阶段显式加入 react 相关入口，避免 rolldown 解析 `react/jsx-runtime`
      // / `react/jsx-dev-runtime` 时返回无后缀路径导致的加载失败（UNLOADABLE_DEPENDENCY）。
      include: ["react", "react-dom", "react/jsx-runtime", "react/jsx-dev-runtime"],
      // pdfjs-dist 是纯 ESM，不需要预构建。上面的 alias 让 dev 依赖扫描把带 ?url 的 worker
      // 当成依赖预构建并崩溃，pdf-viewer 动态导入随之 504；排除后直接按源文件提供。
      exclude: ["pdfjs-dist"],
    },
    worker: {
      rollupOptions: {
        // @pierre/diffs 的 worker 入口依赖 import 后注册 message 监听。
        // 它的 package sideEffects 漏声明会让生产 worker 子构建被摇成 0B；
        // 只关闭 worker 构建的摇树，避免影响主包。
        treeshake: false,
      },
    },
    define: {
      __NIBI_VERSION__: JSON.stringify(remoteFrontendVersion),
      __NIBI_MIN_COMPATIBLE_VERSION__: JSON.stringify(minCompatibleVersion),
      __NIBI_COMMIT__: JSON.stringify(env.NIBI_COMMIT || "unknown"),
      __NIBI_ENV__: JSON.stringify(nibiEnv),
      "import.meta.env.VITE_NIBI_BASE_URL": JSON.stringify(nibiEndpointOrigin),
      // 兼容旧 Web runtime 读取名；新代码统一读 VITE_NIBI_BASE_URL。
      "import.meta.env.VITE_NIBI_ENDPOINT_ORIGIN": JSON.stringify(nibiEndpointOrigin),
    },
    build: {
      // 这里不过滤 modulepreload。入口的静态依赖（语言包、界面库、高亮引擎等）必须和入口脚本
      // 同时开始下载；把它们从预加载清单里去掉，只会让它们等入口脚本下载并解析之后才被发现。
      // 真正按需加载的分块本来就不在入口的预加载清单里，不需要在这里再筛一遍。
      rolldownOptions: {
        output: {
          codeSplitting: {
            minSize: 20_000,
            groups: [
              // 入口首屏真正静态依赖的第三方模块必须单独成组，并且优先级要高于下面所有分组。
              // 分组默认会把它收录的模块的依赖一起收进来：下面某个分组收录一个大库时，会把同时被
              // 入口静态依赖的公共模块（列表虚拟滚动、按需加载用的预加载函数等）一起收走，入口为了
              // 拿到这些公共模块只能把整个分组当作首屏静态依赖下载。实测 Office 分组因此进了登录页
              // 首屏（4.07 MB，占首屏脚本的 46%）。这一组先把这些模块接走，其余分组就收录不到它们，
              // Office、PDF、图表、流程图这些库真正用到时才下载。
              // 不设 maxSize：拆成多块后这几块之间会互相引用，合成一块则没有互相引用的分块。
              {
                name: "initial-vendor",
                priority: 100,
                tags: ["$initial"],
                test: /[\\/]node_modules[\\/]/,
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
              // 这里不给 lucide-react 单独分组。ClientSceneLucideIcon 按服务端下发的名称动态加载图标
              // （lucide-react/dynamic 的全量映射，约 1600 个模块），而图标模块同时被包内的桶文件
              // 静态 re-export，分块阶段分不出哪些图标真的被页面静态用到。整包并成一组时，组里只要有
              // 一个静态引用，整个图标库就随首屏加载（实测约 650 KB）。不分组则每个图标是自己的
              // 懒加载分块，与桌面端一致：用到哪个才取哪个。
              {
                name: "vendor-ui",
                priority: 25,
                test: /[\\/]node_modules[\\/](?:@radix-ui|radix-ui|cmdk|sonner|vaul|react-resizable-panels)[\\/]/,
              },
              {
                name: "vendor-lexical",
                priority: 20,
                test: /[\\/]node_modules[\\/](?:lexical|@lexical)[\\/]/,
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
                test: /[\\/]node_modules[\\/](?:mermaid|cytoscape|dagre|elkjs|khroma)[\\/]/,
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
                name: "vendor-shiki-core",
                priority: 20,
                test: /[\\/]node_modules[\\/]@shikijs[\\/](?:core|engine-javascript|engine-oniguruma|types|transformers|vscode-textmate)[\\/]/,
              },
            ],
          },
        },
      },
      // 生产不在浏览器产物暴露 sourceMappingURL，避免客户端侧还原业务源码。
      // 远控页发布构建额外设 NIBI_WEB_SOURCEMAP=off：连隐藏的 .map 也不生成，部署目录不留源码。
      sourcemap: env.NIBI_WEB_SOURCEMAP === "off" ? false : mode === "production" ? "hidden" : true,
    },
  };
});
