import React from "react";
import { useTr } from "../i18n";

type InlineToken =
  | { kind: "text"; text: string }
  | { kind: "code"; text: string }
  | { kind: "link"; text: string; href: string }
  | { kind: "image"; alt: string; src: string };

function tokenizeInline(input: string): InlineToken[] {
  const out: InlineToken[] = [];

  function pushText(t: string) {
    if (!t) return;
    out.push({ kind: "text", text: t });
  }

  let cursor = 0;
  while (cursor < input.length) {
    const ch = input[cursor];

    // Inline code: `...`
    if (ch === "`") {
      const end = input.indexOf("`", cursor + 1);
      if (end !== -1) {
        pushText(input.slice(0, cursor));
        out.push({ kind: "code", text: input.slice(cursor + 1, end) });
        input = input.slice(end + 1);
        cursor = 0;
        continue;
      }
    }

    // Image: ![alt](src)
    if (ch === "!" && input[cursor + 1] === "[") {
      const closeAlt = input.indexOf("]", cursor + 2);
      if (closeAlt !== -1 && input[closeAlt + 1] === "(") {
        const closeParen = input.indexOf(")", closeAlt + 2);
        if (closeParen !== -1) {
          pushText(input.slice(0, cursor));
          out.push({
            kind: "image",
            alt: input.slice(cursor + 2, closeAlt),
            src: input.slice(closeAlt + 2, closeParen),
          });
          input = input.slice(closeParen + 1);
          cursor = 0;
          continue;
        }
      }
    }

    // Link: [text](href)
    if (ch === "[") {
      const closeText = input.indexOf("]", cursor + 1);
      if (closeText !== -1 && input[closeText + 1] === "(") {
        const closeParen = input.indexOf(")", closeText + 2);
        if (closeParen !== -1) {
          pushText(input.slice(0, cursor));
          out.push({
            kind: "link",
            text: input.slice(cursor + 1, closeText),
            href: input.slice(closeText + 2, closeParen),
          });
          input = input.slice(closeParen + 1);
          cursor = 0;
          continue;
        }
      }
    }

    cursor++;
  }

  pushText(input);
  return out;
}

function slugifyHeading(text: string): string {
  const lower = text
    .trim()
    .toLowerCase()
    .replace(/[`*_]/g, "")
    .replace(/[^a-z0-9\s-]/g, "")
    .replace(/\s+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-+|-+$/g, "");
  return lower;
}

type MarkdownRenderProps = {
  markdown: string;
  onOpenLink?: (href: string) => void;
  onLoadAssetDataUrl?: (assetPath: string) => Promise<string | null>;
};

export function MarkdownView(props: MarkdownRenderProps) {
  const tr = useTr();
  const [assetCache, setAssetCache] = React.useState<Record<string, string>>({});
  const [assetErrors, setAssetErrors] = React.useState<Record<string, boolean>>({});

  const lines = React.useMemo(() => props.markdown.split(/\r?\n/g), [props.markdown]);

  const elements: React.ReactNode[] = [];
  let inFence = false;
  let fenceLang = "";
  let fenceLines: string[] = [];
  let listLines: string[] = [];
  let paraLines: string[] = [];
  const headingCounts = new Map<string, number>();

  function flushParagraph() {
    const text = paraLines.join(" ").trim();
    paraLines = [];
    if (!text) return;
    elements.push(
      <p key={`p:${elements.length}`} className="my-2.5 leading-7">
        {renderInline(text)}
      </p>,
    );
  }

  function flushList() {
    const items = listLines;
    listLines = [];
    if (items.length === 0) return;
    elements.push(
      <ul key={`ul:${elements.length}`} className="my-2.5 list-disc pl-5">
        {items.map((li, idx) => (
          <li key={idx} className="my-1">
            {renderInline(li)}
          </li>
        ))}
      </ul>,
    );
  }

  function flushFence() {
    const code = fenceLines.join("\n");
    fenceLines = [];
    const lang = fenceLang;
    fenceLang = "";
    elements.push(
      <pre
        key={`pre:${elements.length}`}
        className="rounded-box bg-neutral text-neutral-content my-3 overflow-x-auto p-3"
      >
        <code data-language={lang}>{code}</code>
      </pre>,
    );
  }

  function headingId(text: string): string {
    const base = slugifyHeading(text);
    const n = (headingCounts.get(base) ?? 0) + 1;
    headingCounts.set(base, n);
    return n === 1 ? base : `${base}-${n - 1}`;
  }

  function renderInline(text: string): React.ReactNode[] {
    const toks = tokenizeInline(text);
    return toks.map((t, idx) => {
      if (t.kind === "text") return <React.Fragment key={idx}>{t.text}</React.Fragment>;
      if (t.kind === "code")
        return (
          <code key={idx} className="bg-base-200 rounded-md px-1 py-0.5 font-mono text-[0.95em]">
            {t.text}
          </code>
        );
      if (t.kind === "link") {
        return (
          <a
            key={idx}
            href={t.href}
            onClick={(e) => {
              e.preventDefault();
              props.onOpenLink?.(t.href);
            }}
            className="link link-primary"
          >
            {t.text}
          </a>
        );
      }
      if (t.kind === "image") {
        const cached = assetCache[t.src];
        const err = assetErrors[t.src];
        if (!cached && !err && props.onLoadAssetDataUrl) {
          // Fire-and-forget; cache result.
          void props
            .onLoadAssetDataUrl(t.src)
            .then((url) => {
              if (!url) {
                setAssetErrors((prev) => ({ ...prev, [t.src]: true }));
                return;
              }
              setAssetCache((prev) => ({ ...prev, [t.src]: url }));
            })
            .catch(() => {
              setAssetErrors((prev) => ({ ...prev, [t.src]: true }));
            });
        }
        if (!cached) {
          return (
            <span key={idx} className="text-base-content/60">
              {tr("[image: {label}]", { label: t.alt || t.src })}
            </span>
          );
        }
        return (
          <img
            key={idx}
            alt={t.alt}
            src={cached}
            className="rounded-box border-base-300 max-w-full border"
          />
        );
      }
      return null;
    });
  }

  for (const line of lines) {
    const fence = line.match(/^```\s*(.*)\s*$/);
    if (fence) {
      if (!inFence) {
        flushParagraph();
        flushList();
        inFence = true;
        fenceLang = fence[1] ?? "";
        continue;
      }
      inFence = false;
      flushFence();
      continue;
    }
    if (inFence) {
      fenceLines.push(line);
      continue;
    }

    const heading = line.match(/^(#{1,6})\s+(.*)$/);
    if (heading) {
      flushParagraph();
      flushList();
      const level = heading[1].length;
      const text = (heading[2] ?? "").trim();
      const id = headingId(text);
      const Tag = `h${Math.min(6, Math.max(1, level))}` as keyof React.JSX.IntrinsicElements;
      elements.push(
        <Tag
          key={`h:${elements.length}`}
          id={id}
          className={
            level <= 2 ? "mt-3.5 mb-2 text-xl font-semibold" : "mt-3 mb-2 text-lg font-semibold"
          }
        >
          {renderInline(text)}
        </Tag>,
      );
      continue;
    }

    const li = line.match(/^\s*-\s+(.*)$/);
    if (li) {
      flushParagraph();
      listLines.push((li[1] ?? "").trim());
      continue;
    }

    if (!line.trim()) {
      flushParagraph();
      flushList();
      continue;
    }

    paraLines.push(line.trim());
  }
  flushParagraph();
  flushList();
  if (inFence) flushFence();

  return <div>{elements}</div>;
}
