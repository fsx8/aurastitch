import React from "react";
import { CompatibilityMatrixView } from "../../help/CompatibilityMatrixView";
import { MarkdownView } from "../../help/markdown";
import { HELP_REGISTRY, type HelpId, type HelpTarget } from "../../help/registry";
import { useTr } from "../../i18n";
import { appInvoke } from "../../runtime";
import { PtWindow, type PtWindowProps } from "../widgets/PtWindow";

type HelpPageResponse = {
  doc_path: string;
  markdown: string;
  resolved_path: string;
  online_url?: string | null;
};

type HelpAssetResponse = {
  asset_path: string;
  mime: string;
  base64: string;
};

function scrollToAnchorWhenReady(anchor: string, attempts = 6) {
  if (!anchor || attempts <= 0) return;
  if (typeof window === "undefined" || typeof document === "undefined") return;
  window.requestAnimationFrame(() => {
    if (typeof document === "undefined") return;
    const el = document.getElementById(anchor);
    if (el) {
      el.scrollIntoView({ block: "start" });
      return;
    }
    window.setTimeout(() => scrollToAnchorWhenReady(anchor, attempts - 1), 16);
  });
}

function isExternalHref(href: string): boolean {
  return /^https?:\/\//.test(href) || href.startsWith("mailto:") || href.startsWith("tel:");
}

function normalizeDocsPath(path: string): string | null {
  const stack: string[] = [];
  for (const part of path.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (stack.length === 0) return null;
      stack.pop();
      continue;
    }
    stack.push(part);
  }
  const normalized = stack.join("/");
  return normalized.startsWith("docs/") ? normalized : null;
}

function resolveHelpTarget(href: string, baseDocPath: string): HelpTarget | null {
  const [rawPath, rawAnchor] = href.split("#", 2);
  if (!rawPath) {
    return rawAnchor ? { docPath: baseDocPath, anchor: rawAnchor } : null;
  }

  const baseParts = baseDocPath.split("/").slice(0, -1);
  const resolvedPath = rawPath.startsWith("docs/")
    ? normalizeDocsPath(rawPath)
    : normalizeDocsPath([...baseParts, ...rawPath.split("/")].join("/"));
  if (!resolvedPath) return null;
  return { docPath: resolvedPath, anchor: rawAnchor || undefined };
}

/**
 * Help content window: the help registry and page loading
 * rehosted from the removed drawer overlay into a `PtWindow` frame, opened
 * from the native Help menu.
 */
export function HelpWindow(props: {
  helpId: HelpId | null;
  frame: PtWindowProps["frame"];
  topZ: number;
  onFocus: () => void;
  onClose: () => void;
  onMove: (x: number, y: number) => void;
  onResize: (width: number, height: number) => void;
  onNavigateToHelpId: (helpId: HelpId) => void;
}) {
  const tr = useTr();
  const [page, setPage] = React.useState<HelpPageResponse | null>(null);
  const [error, setError] = React.useState<string | null>(null);
  const [loading, setLoading] = React.useState(false);
  const [activeTarget, setActiveTarget] = React.useState<HelpTarget | null>(null);

  React.useEffect(() => {
    if (!props.helpId) {
      setActiveTarget(null);
      return;
    }
    setActiveTarget(HELP_REGISTRY[props.helpId]);
  }, [props.helpId]);

  const target = activeTarget;

  React.useEffect(() => {
    if (!props.helpId || !target) {
      setPage(null);
      setError(null);
      setLoading(false);
      return;
    }

    setLoading(true);
    setError(null);
    setPage(null);

    appInvoke<HelpPageResponse>("help_get_page", { doc_path: target.docPath })
      .then((p) => {
        setPage(p);
        setLoading(false);
      })
      .catch((e) => {
        setError(String(e));
        setLoading(false);
      });
  }, [props.helpId, target]);

  React.useEffect(() => {
    if (!page || !target?.anchor) return;
    scrollToAnchorWhenReady(target.anchor);
  }, [page, target?.anchor]);

  async function loadAssetDataUrl(assetPath: string): Promise<string | null> {
    try {
      const baseDoc = page?.doc_path ?? activeTarget?.docPath ?? "";
      const baseDir = baseDoc.includes("/") ? baseDoc.split("/").slice(0, -1).join("/") : "";
      const normalized = assetPath.startsWith("docs/")
        ? assetPath
        : baseDir
          ? `${baseDir}/${assetPath.replace(/^\.\//, "")}`
          : assetPath.replace(/^\.\//, "");
      const res = await appInvoke<HelpAssetResponse>("help_get_asset_base64", {
        asset_path: normalized,
      });
      return `data:${res.mime};base64,${res.base64}`;
    } catch {
      return null;
    }
  }

  function openLink(href: string) {
    if (isExternalHref(href)) {
      void appInvoke("open_external", { url: href }).catch(() => {});
      return;
    }

    if (href.startsWith("#")) {
      scrollToAnchorWhenReady(href.slice(1));
      return;
    }

    const baseDocPath = page?.doc_path ?? activeTarget?.docPath ?? "";
    const resolved = resolveHelpTarget(href, baseDocPath);
    if (!resolved) return;
    const matchingHelpId = (Object.entries(HELP_REGISTRY) as [HelpId, HelpTarget][]).find(
      ([, entry]) => entry.docPath === resolved.docPath && !resolved.anchor && !entry.anchor,
    )?.[0];
    if (matchingHelpId) {
      props.onNavigateToHelpId(matchingHelpId);
    }
    setActiveTarget(resolved);
  }

  const title = props.helpId ? (HELP_REGISTRY[props.helpId]?.title ?? tr("Help")) : tr("Help");

  return (
    <PtWindow
      id="help"
      title={`${tr("Help")}: ${title}`}
      frame={props.frame}
      topZ={props.topZ}
      onFocus={props.onFocus}
      onClose={props.onClose}
      onMove={props.onMove}
      onResize={props.onResize}
    >
      <div className="overflow-auto p-3 text-sm">
        {loading ? (
          <div className="text-sm opacity-70">{tr("Loading help…")}</div>
        ) : error ? (
          <pre className="text-sm whitespace-pre-wrap">{error}</pre>
        ) : page ? (
          page.doc_path === "docs/compatibility/compatibility_matrix.json" ? (
            <CompatibilityMatrixView jsonText={page.markdown} />
          ) : (
            <MarkdownView
              markdown={page.markdown}
              onOpenLink={openLink}
              onLoadAssetDataUrl={loadAssetDataUrl}
            />
          )
        ) : (
          <div className="text-sm opacity-70">{tr("(no help target)")}</div>
        )}
      </div>
    </PtWindow>
  );
}
