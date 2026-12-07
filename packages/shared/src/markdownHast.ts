import { isLocalEditorFileUrl } from "@t3tools/contracts";
import type { Root } from "hast";
import { defaultSchema, sanitize, type Schema } from "hast-util-sanitize";

import { CODEX_ARTIFACT_TEMPLATE_HAST_PROPERTIES } from "./codexArtifactTemplates.ts";
import { parseFileUrlHref } from "./fileLinks.ts";
import {
  isWindowsDrivePathHref,
  normalizeMarkdownLinkDestination,
  parseMarkdownSandboxFileLink,
} from "./markdownLinks.ts";
import { isNetworkPath } from "./path.ts";

type MarkdownImageHastNode = {
  type?: string;
  value?: string;
  tagName?: string;
  properties?: Record<string, unknown>;
  children?: MarkdownImageHastNode[];
};

function meaningfulHastChildren(node: MarkdownImageHastNode): MarkdownImageHastNode[] {
  return (node.children ?? []).filter(
    (child) => !(child.type === "text" && (child as { value?: string }).value?.trim() === ""),
  );
}

const STANDALONE_IMAGE_BLOCKS = new Set([
  "p",
  "div",
  "li",
  "td",
  "th",
  "figure",
  "center",
  "blockquote",
]);

function soleImageDescendant(node: MarkdownImageHastNode): MarkdownImageHastNode | undefined {
  const children = meaningfulHastChildren(node);
  if (children.length !== 1) return undefined;
  const only = children[0];
  if (only?.type !== "element") return undefined;
  if (only.tagName === "img") return only;
  return only.tagName === "a" || only.tagName === "strong" || only.tagName === "em"
    ? soleImageDescendant(only)
    : undefined;
}

function markStandaloneImages(node: MarkdownImageHastNode) {
  if (node.type === "root" || (node.tagName && STANDALONE_IMAGE_BLOCKS.has(node.tagName))) {
    const image = soleImageDescendant(node);
    if (image) image.properties = { ...image.properties, dataStandalone: true };
  }
  node.children?.forEach((child) => {
    if (child.type === "element") markStandaloneImages(child);
  });
}

const COLOR_SCHEME_MEDIA = /^\(\s*prefers-color-scheme\s*:\s*(dark|light)\s*\)$/i;

function normalizeHttpScheme(url: string): string {
  return url.replace(/^https?:/i, (scheme) => scheme.toLowerCase());
}

/**
 * The renderer resolves an `<img>`'s `src` (workspace files, host media) but never a `<source>`'s
 * `srcset`, which would load unresolved whenever its media matched. A color-scheme source moves
 * onto the `<img>` for the renderer to pick by theme; every source is then dropped.
 */
function moveColorSchemeSourcesToImage(picture: MarkdownImageHastNode) {
  if (!picture.children) return;
  const image = picture.children.find((child) => child.tagName === "img");
  for (const source of picture.children) {
    if (source.tagName !== "source" || !image) continue;
    const media = source.properties?.media;
    const scheme = typeof media === "string" ? COLOR_SCHEME_MEDIA.exec(media)?.[1] : undefined;
    const srcSet = source.properties?.srcSet;
    const candidate = Array.isArray(srcSet) ? srcSet[0] : srcSet;
    // A candidate's URL runs to the first space (a descriptor such as `2x` may follow).
    const url =
      typeof candidate === "string" ? candidate.trim().split(/\s/, 1)[0]?.replace(/,+$/, "") : "";
    const key = scheme?.toLowerCase() === "dark" ? "dataDarkSrc" : "dataLightSrc";
    // As in a browser, the first source that matches a scheme is the one shown.
    if (scheme && url && image.properties?.[key] === undefined) {
      // The sanitizer reads a drive letter as a protocol; as a file URL it resolves to the same path.
      const value = isWindowsDrivePathHref(url) ? `file:///${url.replaceAll("\\", "/")}` : url;
      image.properties = { ...image.properties, [key]: value };
    }
  }
  picture.children = picture.children.filter((child) => child.tagName !== "source");
}

export function rehypePreserveImageSourceMeta() {
  return (tree: MarkdownImageHastNode) => {
    const visit = (node: MarkdownImageHastNode) => {
      const src = node.properties?.src;
      const title = node.properties?.title;
      if (node.type === "element" && node.tagName === "picture") {
        moveColorSchemeSourcesToImage(node);
      }
      if (node.type === "element" && node.tagName === "img") {
        node.properties = {
          ...node.properties,
          ...(typeof src === "string" && isWindowsDrivePathHref(src) ? { dataLocalSrc: src } : {}),
          ...(typeof title === "string" ? { dataMarkdownTitle: title } : {}),
        };
        for (const key of ["src", "dataDarkSrc", "dataLightSrc"]) {
          const value = node.properties[key];
          if (typeof value === "string") node.properties[key] = normalizeHttpScheme(value);
        }
      }
      node.children?.forEach(visit);
    };

    visit(tree);
    markStandaloneImages(tree);
  };
}

const IMAGE_SRC_PROTOCOLS = [...(defaultSchema.protocols?.src ?? []), "file", "t3-context"];

// The sanitizer compares schemes case-sensitively, so lowercase accepted file link schemes first.
function normalizeLocalFileHref(href: string): string {
  if (/^sandbox:/i.test(href)) {
    return parseMarkdownSandboxFileLink(href) ? href.replace(/^sandbox:/i, "sandbox:") : "";
  }
  try {
    const url = new URL(href);
    return isLocalEditorFileUrl(url) ? url.href : href;
  } catch {
    // Not an absolute URL; the sanitizer decides.
    return href;
  }
}

/**
 * Extracts a local filesystem target (path plus optional line hash) from a `file:` link so it
 * survives HAST sanitization via `dataLocalHref` while `href` itself stays strictly `http(s)`.
 * Rejects network/UNC hosts such as `file://attacker.test/...`.
 */
function localFileLinkTarget(href: string): string | null {
  const destination = normalizeMarkdownLinkDestination(href);
  if (!/^file:/i.test(destination)) return null;
  const target = parseFileUrlHref(destination);
  if (!target || isNetworkPath(target.path)) return null;
  return `${target.path}${target.hash}`;
}

export function rehypeNormalizeLocalFileLinks() {
  return (tree: MarkdownImageHastNode) => {
    const visit = (node: MarkdownImageHastNode) => {
      if (node.type === "element" && node.tagName === "a") {
        const href = node.properties?.href;
        const localHref = typeof href === "string" ? localFileLinkTarget(href) : null;
        const normalized =
          typeof href === "string" ? normalizeLocalFileHref(normalizeHttpScheme(href)) : href;
        if (
          localHref !== null ||
          normalized !== href ||
          node.properties?.dataLocalHref !== undefined
        ) {
          const { dataLocalHref: _authoredLocalHref, ...rest } = node.properties ?? {};
          node.properties = {
            ...rest,
            ...(typeof normalized === "string" ? { href: normalized } : {}),
            ...(localHref !== null ? { dataLocalHref: localHref } : {}),
          };
        }
      }
      node.children?.forEach(visit);
    };

    visit(tree);
  };
}

export const CHAT_MARKDOWN_SANITIZE_SCHEMA = {
  ...defaultSchema,
  attributes: {
    ...defaultSchema.attributes,
    "*": (defaultSchema.attributes?.["*"] ?? []).filter((attribute) => attribute !== "title"),
    // Fence languages plus the two math classes the web chat's math plugin emits.
    code: [
      ["className", /^language-./, "math-inline", "math-display"],
      "dataCodeMeta",
      "dataInlineCode",
    ],
    blockquote: [...(defaultSchema.attributes?.blockquote ?? []), "dataAlert"],
    // Spaces typed at the start of a user's line (keepLeadingWhitespace).
    span: [...(defaultSchema.attributes?.span ?? []), "dataLeadingWhitespace"],
    div: [...(defaultSchema.attributes?.div ?? []), ...CODEX_ARTIFACT_TEMPLATE_HAST_PROPERTIES],
    a: [...(defaultSchema.attributes?.a ?? []), "dataLocalHref", "dataPullRequestAutolink"],
    img: [
      ...(defaultSchema.attributes?.img ?? []),
      "dataDarkSrc",
      "dataLightSrc",
      "dataLocalSrc",
      "dataMarkdownTitle",
      "dataStandalone",
    ],
  },
  protocols: {
    ...defaultSchema.protocols,
    href: ["http", "https"],
    src: IMAGE_SRC_PROTOCOLS,
    dataDarkSrc: IMAGE_SRC_PROTOCOLS,
    dataLightSrc: IMAGE_SRC_PROTOCOLS,
  },
} satisfies Schema;

/** Sanitizes one tree with the chat's schema, as the last rehype plugin does. */
export const sanitizeChatHast = (tree: Root): Root =>
  sanitize(tree, CHAT_MARKDOWN_SANITIZE_SCHEMA) as Root;

export type ChatMarkdownLinkProperties = {
  readonly href?: unknown;
  readonly dataLocalHref?: unknown;
};

/** Returns a link's effective href, falling back to a sanitized local file target. */
export function chatMarkdownLinkHref(properties?: ChatMarkdownLinkProperties): string | undefined {
  if (typeof properties?.href === "string" && properties.href.length > 0) {
    return properties.href;
  }
  return typeof properties?.dataLocalHref === "string" && properties.dataLocalHref.length > 0
    ? properties.dataLocalHref
    : undefined;
}

export type ChatMarkdownImageProperties = {
  readonly src?: unknown;
  readonly dataLocalSrc?: unknown;
  readonly dataDarkSrc?: unknown;
  readonly dataLightSrc?: unknown;
};

/** Keep the authored path for file links and normalize Windows separators for classification. */
export function chatMarkdownImageSource(
  properties?: ChatMarkdownImageProperties,
  theme?: "dark" | "light",
) {
  const themeSrc =
    theme === undefined
      ? undefined
      : properties?.[theme === "dark" ? "dataDarkSrc" : "dataLightSrc"];
  const localSrc = typeof themeSrc === "string" ? undefined : properties?.dataLocalSrc;
  const source =
    typeof themeSrc === "string"
      ? themeSrc
      : typeof localSrc === "string"
        ? localSrc
        : properties?.src;
  if (typeof source !== "string") return null;
  const authoredSrc = normalizeMarkdownLinkDestination(source);
  return {
    authoredSrc,
    classifiedSrc: typeof localSrc === "string" ? authoredSrc.replaceAll("\\", "/") : authoredSrc,
  };
}
