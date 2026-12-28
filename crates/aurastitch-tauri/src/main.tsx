import React from "react";
import ReactDOM from "react-dom/client";
import "@fontsource-variable/inter";
import "./styles.css";
// Token + widget layer: loaded after the DaisyUI base so the
// .pt-* rules win where both target the same elements.
import "./workbench/theme.css";
import { CrashScreen } from "./app/CrashScreen";
import { I18nProvider, normalizeLocale, useI18n } from "./i18n";
import { appInvoke, hasDesktopRuntime } from "./runtime";
import { applyStartTheme } from "./theme";

const App = React.lazy(() => import("./App"));
const StandaloneViewerApp = React.lazy(() => import("./StandaloneViewerApp"));

type LaunchContext = {
  kind: "none" | "project" | "viewer" | "batch_list" | "unsupported";
  path: string | null;
  message: string | null;
  restored_session: boolean;
};

function BrowserDevNotice() {
  const profileExample = import.meta.env.DEV
    ? `${window.location.origin}/?mode=browser-mock&tab=source_images`
    : null;

  return (
    <div className="bg-base-100 text-base-content grid min-h-screen place-items-center p-6">
      <div className="border-base-300/50 bg-base-200 w-full max-w-2xl rounded-xl border p-6 shadow-2xl">
        <div className="text-base-content/45 text-[11px] font-semibold tracking-[0.14em] uppercase">
          AuraStitch Desktop
        </div>
        <h1 className="my-2 text-4xl leading-tight font-semibold">
          This frontend expects the Tauri runtime.
        </h1>
        <p className="text-base-content/70 m-0 text-base leading-7">
          Opening the Vite dev server directly in a normal browser does not provide the native Tauri
          APIs, so desktop-only calls like window metadata and IPC are unavailable here.
        </p>
        <pre className="bg-neutral text-neutral-content mt-5 overflow-x-auto rounded-2xl p-4 text-sm">
          {`cd crates/aurastitch-tauri
pnpm tauri dev`}
        </pre>
        {profileExample ? (
          <>
            <div className="text-base-content/60 mt-5 text-xs font-bold tracking-[0.12em] uppercase">
              Browser Profiling
            </div>
            <p className="text-base-content/70 m-0 mt-2 text-base leading-7">
              For browser-based UI work, use the official mocked desktop harness instead of the
              plain root URL.
            </p>
            <pre className="bg-neutral text-neutral-content mt-4 overflow-x-auto rounded-2xl p-4 text-sm">
              {`cd crates/aurastitch-tauri
pnpm run browser:dev

# manual URL
${profileExample}`}
            </pre>
          </>
        ) : null}
      </div>
    </div>
  );
}

function BootstrapApp() {
  const hasRuntime = hasDesktopRuntime();
  const [launchContext, setLaunchContext] = React.useState<LaunchContext | null | undefined>(
    undefined,
  );
  const forceViewer = React.useMemo(() => {
    const params = new URLSearchParams(window.location.search);
    return params.get("mode") === "viewer";
  }, []);

  React.useEffect(() => {
    if (!hasRuntime) return;
    appInvoke<LaunchContext>("app_get_launch_context")
      .then((value) => setLaunchContext(value))
      .catch(() =>
        setLaunchContext({ kind: "none", path: null, message: null, restored_session: false }),
      );
  }, [hasRuntime]);

  if (!hasRuntime) {
    return <BrowserDevNotice />;
  }

  if (launchContext === undefined) {
    return null;
  }

  if (forceViewer || launchContext?.kind === "viewer") {
    return (
      <React.Suspense fallback={null}>
        <StandaloneViewerApp initialPath={launchContext?.path ?? null} />
      </React.Suspense>
    );
  }

  return (
    <React.Suspense fallback={null}>
      <App launchContext={launchContext ?? null} />
    </React.Suspense>
  );
}

function LocaleLoader() {
  const { setLocale } = useI18n();
  React.useEffect(() => {
    if (!hasDesktopRuntime()) {
      return;
    }
    type SettingsGetResponse = { preferences?: { language?: unknown } };
    appInvoke<SettingsGetResponse>("settings_get")
      .then((s) => setLocale(normalizeLocale(s?.preferences?.language)))
      .catch(() => {});
  }, [setLocale]);
  return null;
}

async function installBrowserMockMode() {
  if (!import.meta.env.DEV) {
    return;
  }

  const params = new URLSearchParams(window.location.search);
  const mode = params.get("mode");
  if (mode !== "browser-mock") {
    return;
  }

  const { installBrowserMockRuntime } = await import("./profile");
  installBrowserMockRuntime(params);
}

async function bootstrap() {
  await installBrowserMockMode();
  applyStartTheme();

  const rootElement = document.getElementById("root")!;
  const root = ((window as unknown as { __aurastitchRoot?: ReactDOM.Root }).__aurastitchRoot ??=
    ReactDOM.createRoot(rootElement));

  root.render(
    <React.StrictMode>
      <I18nProvider>
        <LocaleLoader />
        <CrashScreen>
          <BootstrapApp />
        </CrashScreen>
      </I18nProvider>
    </React.StrictMode>,
  );
}

void bootstrap();
