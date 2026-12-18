import { Component } from "react";
import type { ErrorInfo, ReactNode } from "react";
import type { Locale } from "@nibi/shared";
import { DEFAULT_LOCALE, isLocale, resolveLocaleFromLanguageTag } from "@nibi/shared";
import { DesktopWindowFrame } from "@/DesktopWindowFrame.js";
import { logger } from "@/logger.js";
import { readPrefs } from "@/lib/nibiStorage.js";
import { reportReactErrorToArms } from "@/lib/reactErrorArmsTelemetry.js";
import { cn } from "@/components/lib/utils.js";
import { Button } from "@/components/ui/button.js";
import { AlertTriangleIcon, RefreshCw } from "lucide-react";

interface AppErrorBoundaryProps {
  children: ReactNode;
  isDesktop?: boolean;
  isMacDesktop?: boolean;
  isWindowsDesktop?: boolean;
  /**
   * React 错误边界捕获的异常不会冒泡到 window.onerror，监控 SDK默认收不到。
   * Desktop 等宿主可传入此回调，将 React 错误边界捕获的异常转发到监控 SDK。
   */
  onCaughtReactError?: (error: Error, errorInfo: ErrorInfo) => void;
  /** 宿主注入紧急重启能力；根边界位于 Provider 外，不能依赖故障子树。未注入的宿主（web/手机）不显示重启按钮。 */
  onRestart?: () => Promise<unknown>;
}

interface AppErrorBoundaryState {
  error: Error | null;
  componentStack: string;
}

export type ScopedErrorBoundaryVariant = "panel" | "inline" | "compact" | "silent";

interface ScopedErrorBoundaryProps {
  children: ReactNode;
  scope: string;
  resetKeys?: readonly unknown[];
  variant?: ScopedErrorBoundaryVariant;
  className?: string;
  onReset?: () => void;
  onCaughtReactError?: (error: Error, errorInfo: ErrorInfo, scope: string) => void;
}

function normalizeError(error: unknown): Error {
  if (error instanceof Error) {
    return error;
  }

  return new Error(typeof error === "string" ? error : "Unknown error");
}

function serializeErrorForLog(error: Error): {
  name: string;
  message: string;
  stack?: string;
} {
  return {
    name: error.name,
    message: error.message,
    ...(error.stack ? { stack: error.stack } : {}),
  };
}

function resolveBoundaryLocale(): Locale {
  if (typeof localStorage !== "undefined" && typeof localStorage.getItem === "function") {
    try {
      const storedPreference = readPrefs().locale;
      if (isLocale(storedPreference)) {
        return storedPreference;
      }
    } catch {
      // 在 Node 测试环境里，可能出现“localStorage 对象存在但能力不完整/不可读”的场景
      // （例如只有占位对象或读取阶段直接抛错）。错误边界若不兜底会在 fallback 渲染期再次崩溃，
      // 用户就会看到白屏。这里吞掉存储层异常，继续回退到 navigator / 默认语言。
    }
  }

  if (typeof navigator !== "undefined") {
    return resolveLocaleFromLanguageTag(navigator.language);
  }

  return DEFAULT_LOCALE;
}

const BOUNDARY_MESSAGES: Record<Locale, Record<string, string>> = {
  "zh-CN": {
    "appError.title": "应用界面出了点问题",
    "appError.description":
      "刚才的页面错误已经被拦住了，所以不会直接白屏。你可以先重试；如果问题持续，再刷新应用恢复界面。",
    "appError.retry": "重试",
    "appError.reload": "刷新应用",
    "appError.restart": "重启应用",
    "appError.hint": "错误详情已记录到诊断日志里，方便继续排查。",
    "appError.details": "查看组件堆栈",
    "appError.unknown": "未知错误",
    "appError.sectionTitle": "这块界面出了点问题",
    "appError.sectionDescription":
      "错误已经限制在当前区域，其它功能可以继续使用。你可以先重试这个区域；如果问题持续，再刷新应用。",
    "appError.sectionRetry": "重试此区域",
    "appError.sectionHint": "错误详情已记录到诊断日志里，方便继续排查。",
  },
  "en-US": {
    "appError.title": "The app ran into a problem",
    "appError.description":
      "The page error was caught, so the app does not need to fall back to a blank screen. Try again first, and refresh the app if the issue keeps happening.",
    "appError.retry": "Try again",
    "appError.reload": "Reload app",
    "appError.restart": "Restart app",
    "appError.hint": "Diagnostic details have been recorded to help investigation.",
    "appError.details": "View component stack",
    "appError.unknown": "Unknown error",
    "appError.sectionTitle": "This section ran into a problem",
    "appError.sectionDescription":
      "The error is isolated to this section, so the rest of the app can keep running. Try this section again first, and refresh the app if the issue keeps happening.",
    "appError.sectionRetry": "Try this section again",
    "appError.sectionHint": "Diagnostic details have been recorded to help investigation.",
  },
  "ja-JP": {
    "appError.description":
      "ページのエラーは捕捉されたため、アプリが空白画面になることはありません。まず再試行し、問題が続く場合はアプリを再読み込みしてください。",
    "appError.details": "コンポーネントスタックを表示",
    "appError.hint": "調査のため診断情報を記録しました。",
    "appError.reload": "アプリを再読み込み",
    "appError.restart": "アプリを再起動",
    "appError.retry": "再試行",
    "appError.sectionDescription":
      "エラーはこのセクション内に限定されているため、アプリの他の部分は引き続き動作します。まずこのセクションを再試行し、問題が続く場合はアプリを再読み込みしてください。",
    "appError.sectionHint": "調査のため診断情報を記録しました。",
    "appError.sectionRetry": "このセクションを再試行",
    "appError.sectionTitle": "このセクションで問題が発生しました",
    "appError.title": "アプリで問題が発生しました",
    "appError.unknown": "不明なエラー",
  },
  "ko-KR": {
    "appError.description":
      "페이지 오류를 포착했으므로 앱이 빈 화면으로 전환될 필요는 없습니다. 먼저 다시 시도하고, 문제가 계속되면 앱을 새로고침하세요.",
    "appError.details": "컴포넌트 스택 보기",
    "appError.hint": "조사에 도움이 되도록 진단 정보가 기록되었습니다.",
    "appError.reload": "앱 다시 로드",
    "appError.restart": "앱 다시 시작",
    "appError.retry": "다시 시도",
    "appError.sectionDescription":
      "오류가 이 섹션에만 국한되어 있어 앱의 나머지 부분은 계속 실행됩니다. 먼저 이 섹션을 다시 시도하고, 문제가 계속되면 앱을 새로고침하세요.",
    "appError.sectionHint": "조사에 도움이 되도록 진단 정보가 기록되었습니다.",
    "appError.sectionRetry": "이 섹션 다시 시도",
    "appError.sectionTitle": "이 섹션에 문제가 발생했습니다",
    "appError.title": "앱에 문제가 발생했습니다",
    "appError.unknown": "알 수 없는 오류",
  },
  "ru-RU": {
    "appError.description":
      "Ошибка страницы перехвачена, поэтому приложение не показывает пустой экран. Сначала попробуйте ещё раз, а если проблема повторяется, перезагрузите приложение.",
    "appError.details": "Показать стек компонентов",
    "appError.hint": "Диагностические сведения записаны для расследования.",
    "appError.reload": "Перезагрузить приложение",
    "appError.restart": "Перезапустить приложение",
    "appError.retry": "Повторить",
    "appError.sectionDescription":
      "Ошибка ограничена этим разделом, остальное приложение продолжает работать. Сначала попробуйте открыть раздел снова, а если проблема повторяется, перезагрузите приложение.",
    "appError.sectionHint": "Диагностические сведения записаны для расследования.",
    "appError.sectionRetry": "Повторить для раздела",
    "appError.sectionTitle": "В этом разделе возникла проблема",
    "appError.title": "В приложении возникла проблема",
    "appError.unknown": "Неизвестная ошибка",
  },
  "es-ES": {
    "appError.title": "La aplicación tuvo un problema",
    "appError.description":
      "Se interceptó el error de la página, así que la aplicación no tiene que mostrar una pantalla en blanco. Primero vuelve a intentarlo y, si el problema persiste, recarga la aplicación.",
    "appError.retry": "Reintentar",
    "appError.reload": "Recargar aplicación",
    "appError.restart": "Reiniciar aplicación",
    "appError.hint": "Se registraron los detalles de diagnóstico para facilitar la investigación.",
    "appError.details": "Ver pila de componentes",
    "appError.unknown": "Error desconocido",
    "appError.sectionTitle": "Esta sección tuvo un problema",
    "appError.sectionDescription":
      "El error está aislado en esta sección, así que el resto de la aplicación puede seguir funcionando. Primero vuelve a intentar cargar esta sección y, si el problema persiste, recarga la aplicación.",
    "appError.sectionRetry": "Reintentar esta sección",
    "appError.sectionHint":
      "Se registraron los detalles de diagnóstico para facilitar la investigación.",
  },
  "pt-BR": {
    "appError.title": "O app encontrou um problema",
    "appError.description":
      "O erro da página foi capturado, então o app não precisa exibir uma tela em branco. Tente novamente primeiro e recarregue o app se o problema persistir.",
    "appError.retry": "Tentar novamente",
    "appError.reload": "Recarregar app",
    "appError.restart": "Reiniciar app",
    "appError.hint": "Os detalhes de diagnóstico foram registrados para ajudar na investigação.",
    "appError.details": "Ver pilha de componentes",
    "appError.unknown": "Erro desconhecido",
    "appError.sectionTitle": "Esta seção encontrou um problema",
    "appError.sectionDescription":
      "O erro está isolado nesta seção, então o restante do app continua funcionando. Tente esta seção novamente primeiro e recarregue o app se o problema persistir.",
    "appError.sectionRetry": "Tentar esta seção novamente",
    "appError.sectionHint":
      "Os detalhes de diagnóstico foram registrados para ajudar na investigação.",
  },
  "hi-IN": {
    "appError.title": "ऐप में समस्या आई",
    "appError.description":
      "पेज की गड़बड़ी को संभाल लिया गया है, इसलिए ऐप की स्क्रीन खाली नहीं होगी। पहले फिर से कोशिश करें। समस्या बनी रहे तो ऐप रीलोड करें।",
    "appError.retry": "फिर कोशिश करें",
    "appError.reload": "ऐप रीलोड करें",
    "appError.restart": "ऐप रीस्टार्ट करें",
    "appError.hint": "समस्या की जाँच के लिए डायग्नोस्टिक विवरण दर्ज कर लिए गए हैं।",
    "appError.details": "कंपोनेंट स्टैक देखें",
    "appError.unknown": "अज्ञात त्रुटि",
    "appError.sectionTitle": "इस हिस्से में समस्या आई",
    "appError.sectionDescription":
      "गड़बड़ी इसी हिस्से तक सीमित है, इसलिए बाकी ऐप काम करता रहेगा। पहले इस हिस्से में फिर से कोशिश करें। समस्या बनी रहे तो ऐप रीलोड करें।",
    "appError.sectionRetry": "इस हिस्से में फिर कोशिश करें",
    "appError.sectionHint": "समस्या की जाँच के लिए डायग्नोस्टिक विवरण दर्ज कर लिए गए हैं।",
  },
  "id-ID": {
    "appError.title": "Aplikasi mengalami masalah",
    "appError.description":
      "Kesalahan pada halaman sudah ditangani sehingga aplikasi tidak menampilkan layar kosong. Coba lagi terlebih dahulu. Jika masalah berulang, segarkan aplikasi.",
    "appError.retry": "Coba lagi",
    "appError.reload": "Muat ulang aplikasi",
    "appError.restart": "Mulai ulang aplikasi",
    "appError.hint": "Detail diagnostik telah dicatat untuk membantu menyelidiki masalah.",
    "appError.details": "Lihat tumpukan komponen",
    "appError.unknown": "Kesalahan tidak diketahui",
    "appError.sectionTitle": "Bagian ini mengalami masalah",
    "appError.sectionDescription":
      "Kesalahan hanya terjadi di bagian ini sehingga bagian lain aplikasi tetap dapat berjalan. Coba lagi bagian ini terlebih dahulu. Jika masalah berulang, segarkan aplikasi.",
    "appError.sectionRetry": "Coba lagi bagian ini",
    "appError.sectionHint": "Detail diagnostik telah dicatat untuk membantu menyelidiki masalah.",
  },
  "tr-TR": {
    "appError.title": "Uygulamada bir sorun oluştu",
    "appError.description":
      "Sayfadaki hata yakalandı, böylece ekran boş kalmadı. Önce yeniden deneyin. Sorun sürerse uygulamayı yenileyin.",
    "appError.retry": "Yeniden dene",
    "appError.reload": "Uygulamayı yeniden yükle",
    "appError.restart": "Uygulamayı yeniden başlat",
    "appError.hint": "Sorunun incelenebilmesi için tanılama ayrıntıları kaydedildi.",
    "appError.details": "Bileşen yığınını görüntüle",
    "appError.unknown": "Bilinmeyen hata",
    "appError.sectionTitle": "Bu bölümde bir sorun oluştu",
    "appError.sectionDescription":
      "Hata bu bölümle sınırlı. Uygulamanın geri kalanı çalışmaya devam edebilir. Önce bu bölümü yeniden deneyin. Sorun sürerse uygulamayı yenileyin.",
    "appError.sectionRetry": "Bu bölümü yeniden dene",
    "appError.sectionHint": "Sorunun incelenebilmesi için tanılama ayrıntıları kaydedildi.",
  },
};

function formatBoundaryMessage(id: string): string {
  const locale = resolveBoundaryLocale();
  return BOUNDARY_MESSAGES[locale][id] ?? BOUNDARY_MESSAGES["en-US"][id] ?? id;
}

function haveResetKeysChanged(
  previousKeys: readonly unknown[] = [],
  nextKeys: readonly unknown[] = [],
): boolean {
  if (previousKeys.length !== nextKeys.length) {
    return true;
  }

  return previousKeys.some((previousKey, index) => !Object.is(previousKey, nextKeys[index]));
}

function ErrorFallback({
  error,
  componentStack,
  onReset,
  onReload,
  onRestart,
  isDesktop,
  isMacDesktop,
  isWindowsDesktop,
}: {
  error: Error;
  componentStack: string;
  onReset: () => void;
  onReload: () => void;
  onRestart?: () => void;
  isDesktop?: boolean;
  isMacDesktop?: boolean;
  isWindowsDesktop?: boolean;
}) {
  const errorSummary = error.message.trim() || formatBoundaryMessage("appError.unknown");

  return (
    <DesktopWindowFrame
      title={formatBoundaryMessage("appError.title")}
      isDesktop={isDesktop}
      isMacDesktop={isMacDesktop}
      isWindowsDesktop={isWindowsDesktop}
    >
      <div className="flex h-full min-h-0 justify-center overflow-y-auto p-6">
        <div
          role="alert"
          // 错误信息和组件堆栈可能非常长，之前外层不可滚动会把内容挤出视口，
          // 用户既看不完堆栈，也点不到“重试/刷新”按钮。这里让 fallback 卡片固定从顶部开始，
          // 并配合外层纵向滚动，确保窗口再小也能完整访问全部操作。
          className="w-full max-w-xl self-start rounded-3xl border border-destructive/20 bg-card p-6 shadow-[var(--nibi-shadow-card)]"
        >
          <div className="flex size-10 items-center justify-center rounded-2xl bg-destructive/10 text-destructive">
            <AlertTriangleIcon className="size-5" />
          </div>

          <h1 className="mt-4 font-display text-ui-lg font-semibold text-foreground">
            {formatBoundaryMessage("appError.title")}
          </h1>
          <p className="mt-2 text-ui-base leading-6 text-foreground-subtle">
            {formatBoundaryMessage("appError.description")}
          </p>

          <div className="mt-4 rounded-2xl border border-border bg-background px-3 py-2 font-mono text-ui-base leading-5 text-foreground-subtle">
            {errorSummary}
          </div>

          <div className="mt-5 flex flex-wrap gap-2">
            <Button type="button" onClick={onReset}>
              {formatBoundaryMessage("appError.retry")}
            </Button>
            <Button type="button" variant="outline" onClick={onReload}>
              <RefreshCw />
              {formatBoundaryMessage("appError.reload")}
            </Button>
            {onRestart ? (
              <Button
                type="button"
                variant="outline"
                onClick={onRestart}
                data-testid="app-error-restart"
              >
                <RefreshCw />
                {formatBoundaryMessage("appError.restart")}
              </Button>
            ) : null}
          </div>

          <p className="mt-4 text-ui-base leading-5 text-foreground-subtle">
            {formatBoundaryMessage("appError.hint")}
          </p>

          {componentStack ? (
            <details className="mt-4 rounded-2xl border border-border bg-background px-3 py-2">
              <summary className="cursor-pointer text-ui-base font-medium text-foreground-subtle">
                {formatBoundaryMessage("appError.details")}
              </summary>
              <pre className="mt-2 max-h-[40vh] overflow-auto whitespace-pre-wrap break-words text-ui-base leading-5 text-foreground-subtle">
                {/* 组件堆栈展开后会瞬间增高，限制 pre 高度并独立滚动，
                    避免 details 撑满全屏导致主操作区被挤出可视区域。 */}
                {componentStack.trim()}
              </pre>
            </details>
          ) : null}
        </div>
      </div>
    </DesktopWindowFrame>
  );
}

function ScopedErrorFallback({
  error,
  componentStack,
  onReset,
  onReload,
  variant = "panel",
  className,
}: {
  error: Error;
  componentStack: string;
  onReset: () => void;
  onReload: () => void;
  variant?: ScopedErrorBoundaryVariant;
  className?: string;
}) {
  if (variant === "silent") {
    return null;
  }

  const errorSummary = error.message.trim() || formatBoundaryMessage("appError.unknown");
  const isCompact = variant === "compact";
  const showDetails = variant !== "compact";

  if (isCompact) {
    return (
      <div
        role="alert"
        className={cn(
          "flex min-h-10 items-center gap-2 border-border bg-surface px-3 py-2",
          className,
        )}
      >
        <AlertTriangleIcon className="size-4 shrink-0 text-destructive" />
        <div className="min-w-0 flex-1">
          <p className="truncate text-ui-base font-medium text-foreground">
            {formatBoundaryMessage("appError.sectionTitle")}
          </p>
          <p className="truncate font-mono text-ui-base text-foreground-subtle">{errorSummary}</p>
        </div>
        <Button type="button" size="sm" variant="outline" onClick={onReset}>
          {formatBoundaryMessage("appError.sectionRetry")}
        </Button>
      </div>
    );
  }

  const content = (
    <>
      <div className="flex size-8 items-center justify-center rounded-lg bg-destructive/10 text-destructive">
        <AlertTriangleIcon className="size-4" />
      </div>
      <h2 className="mt-3 text-ui-base font-medium text-foreground">
        {formatBoundaryMessage("appError.sectionTitle")}
      </h2>
      <p className="mt-1 text-ui-base leading-5 text-foreground-subtle">
        {formatBoundaryMessage("appError.sectionDescription")}
      </p>
      <div className="mt-3 rounded-lg border border-border bg-background px-3 py-2 font-mono text-ui-base leading-5 text-foreground-subtle">
        {errorSummary}
      </div>
      <div className="mt-4 flex flex-wrap gap-2">
        <Button type="button" size="sm" onClick={onReset}>
          {formatBoundaryMessage("appError.sectionRetry")}
        </Button>
        <Button type="button" size="sm" variant="outline" onClick={onReload}>
          <RefreshCw />
          {formatBoundaryMessage("appError.reload")}
        </Button>
      </div>
      <p className="mt-3 text-ui-base leading-5 text-foreground-subtle">
        {formatBoundaryMessage("appError.sectionHint")}
      </p>
      {showDetails && componentStack ? (
        <details className="mt-3 rounded-lg border border-border bg-background px-3 py-2">
          <summary className="cursor-pointer text-ui-base font-medium text-foreground-subtle">
            {formatBoundaryMessage("appError.details")}
          </summary>
          <pre className="mt-2 max-h-[32vh] overflow-auto whitespace-pre-wrap break-words text-ui-base leading-5 text-foreground-subtle">
            {componentStack.trim()}
          </pre>
        </details>
      ) : null}
    </>
  );

  if (variant === "inline") {
    return (
      <div
        role="alert"
        className={cn("w-full rounded-xl border border-destructive/20 bg-surface p-4", className)}
      >
        {content}
      </div>
    );
  }

  return (
    <div
      role="alert"
      className={cn(
        "flex h-full min-h-0 items-center justify-center overflow-auto bg-background p-4",
        className,
      )}
    >
      <div className="w-full max-w-md rounded-xl border border-destructive/20 bg-surface p-4 shadow-[var(--nibi-shadow-card)]">
        {content}
      </div>
    </div>
  );
}

/**
 * AppErrorBoundary —— React 根级错误边界
 *
 * renderer 入口若直接把 NibiIntlProvider / Root 挂到 createRoot，
 * 一旦某个 Provider 或页面组件在 render / lifecycle 阶段抛错，React 会整棵树卸载，
 * 用户看到的就只剩一张白屏。这里包一层共享根级边界，把异常收敛成可恢复 fallback，
 * 至少保证界面还能给出“重试 / 刷新”的出口，并把错误打到统一 UI 日志里。
 */
export class AppErrorBoundary extends Component<AppErrorBoundaryProps, AppErrorBoundaryState> {
  state: AppErrorBoundaryState = {
    error: null,
    componentStack: "",
  };

  static getDerivedStateFromError(error: unknown): AppErrorBoundaryState {
    return {
      error: normalizeError(error),
      componentStack: "",
    };
  }

  override componentDidCatch(error: unknown, errorInfo: ErrorInfo) {
    const normalizedError = normalizeError(error);
    logger.error(
      "[AppErrorBoundary] React subtree crashed:",
      // Error 对象跨 preload 日志 bridge 序列化后会变成 {}，
      // 导致 Maximum update depth 等关键 message 丢失。这里显式展开可诊断字段。
      serializeErrorForLog(normalizedError),
      errorInfo.componentStack,
    );
    this.props.onCaughtReactError?.(normalizedError, errorInfo);
    // React 错误边界拦截了异常、阻止其冒泡到 window.onerror，RUM Browser SDK 默认收不到。
    // 主动转发到 ARMS 自定义事件干道（reporter 在 renderer 入口早注入），补上根级渲染崩溃盲区。
    reportReactErrorToArms({
      error: normalizedError,
      componentStack: errorInfo.componentStack ?? "",
    });
    this.setState({ componentStack: errorInfo.componentStack ?? "" });
  }

  private handleReset = () => {
    this.setState({
      error: null,
      componentStack: "",
    });
  };

  private handleReload = () => {
    if (typeof window !== "undefined") {
      window.location.reload();
    }
  };

  private handleRestart = () => {
    void this.props.onRestart?.().catch((error: unknown) => {
      logger.error("[AppErrorBoundary] restart failed:", error);
    });
  };

  override render() {
    if (!this.state.error) {
      return this.props.children;
    }

    return (
      <ErrorFallback
        error={this.state.error}
        componentStack={this.state.componentStack}
        onReset={this.handleReset}
        onReload={this.handleReload}
        onRestart={this.props.onRestart ? this.handleRestart : undefined}
        isDesktop={this.props.isDesktop}
        isMacDesktop={this.props.isMacDesktop}
        isWindowsDesktop={this.props.isWindowsDesktop}
      />
    );
  }
}

/**
 * ScopedErrorBoundary —— 局部 UI 故障隔离边界
 *
 * 只有根级错误边界时，workspace 内任意一个面板 render 抛错都会一路冒泡到根，
 * 最终把整套界面替换成全屏错误页。这里提供可复用的局部边界，让 sidebar、chat、
 * terminal、side pane 等区域各自失败各自恢复，避免单个组件问题扩大成整窗不可用。
 */
export class ScopedErrorBoundary extends Component<
  ScopedErrorBoundaryProps,
  AppErrorBoundaryState
> {
  state: AppErrorBoundaryState = {
    error: null,
    componentStack: "",
  };

  static getDerivedStateFromError(error: unknown): AppErrorBoundaryState {
    return {
      error: normalizeError(error),
      componentStack: "",
    };
  }

  override componentDidCatch(error: unknown, errorInfo: ErrorInfo) {
    const normalizedError = normalizeError(error);
    logger.error(
      `[ScopedErrorBoundary:${this.props.scope}] React subtree crashed:`,
      // Error 对象跨 preload 日志 bridge 序列化后会变成 {}，
      // 局部边界需要保留 message/stack 才能定位 UI 更新循环。
      serializeErrorForLog(normalizedError),
      errorInfo.componentStack,
    );
    this.props.onCaughtReactError?.(normalizedError, errorInfo, this.props.scope);
    // 同根级边界：scoped 区域捕获的渲染异常同样不会冒泡到 RUM，按 scope 区分上报，
    // 让 sidebar/chat/terminal/settings 等局部崩溃在 RUM 里可见、可定位。
    reportReactErrorToArms({
      error: normalizedError,
      componentStack: errorInfo.componentStack ?? "",
      scope: this.props.scope,
    });
    this.setState({ componentStack: errorInfo.componentStack ?? "" });
  }

  override componentDidUpdate(previousProps: ScopedErrorBoundaryProps) {
    if (this.state.error && haveResetKeysChanged(previousProps.resetKeys, this.props.resetKeys)) {
      // 局部 fallback 如果不随 workspace/task/tab 切换自动清空，
      // 用户离开出错区域后再回来仍会看到旧错误。resetKeys 变化时重置边界，
      // 让新的隔离上下文可以重新渲染。
      this.setState({
        error: null,
        componentStack: "",
      });
    }
  }

  private handleReset = () => {
    this.setState({
      error: null,
      componentStack: "",
    });
    this.props.onReset?.();
  };

  private handleReload = () => {
    if (typeof window !== "undefined") {
      window.location.reload();
    }
  };

  override render() {
    if (!this.state.error) {
      return this.props.children;
    }

    return (
      <ScopedErrorFallback
        error={this.state.error}
        componentStack={this.state.componentStack}
        onReset={this.handleReset}
        onReload={this.handleReload}
        variant={this.props.variant}
        className={this.props.className}
      />
    );
  }
}
