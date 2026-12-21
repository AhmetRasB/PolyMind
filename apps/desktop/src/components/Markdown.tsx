import { memo, useDeferredValue, isValidElement, type ReactNode } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import rehypeHighlight from "rehype-highlight";
import { CodeBlock } from "./CodeBlock";

function nodeText(n: ReactNode): string {
  if (n == null || typeof n === "boolean") return "";
  if (typeof n === "string" || typeof n === "number") return String(n);
  if (Array.isArray(n)) return n.map(nodeText).join("");
  if (isValidElement(n)) return nodeText((n.props as any).children);
  return "";
}

const plugins = [remarkGfm];
const rehype = [[rehypeHighlight, { detect: false, ignoreMissing: true }]] as any;

const components = {
  pre({ children }: any) {
    const code: any = Array.isArray(children) ? children[0] : children;
    const cls: string = code?.props?.className ?? "";
    const lang = /language-([\w-]+)/.exec(cls)?.[1] ?? "";
    return <CodeBlock lang={lang} text={nodeText(code?.props?.children).replace(/\n$/, "")}>{code?.props?.children}</CodeBlock>;
  },
  a({ href, children }: any) {
    return <a href={href} target="_blank" rel="noreferrer noopener">{children}</a>;
  },
  // Security: model-written Markdown must not load remote images (tracking / data exfiltration through the URL).
  // Only inline data: and blob: images are rendered; anything else is shown as a plain link.
  img({ src, alt }: any) {
    const s = typeof src === "string" ? src : "";
    if (/^(data:image\/|blob:)/i.test(s)) return <img src={s} alt={alt ?? ""} />;
    return <span className="text-faint">[image blocked{alt ? ": " + alt : ""}]</span>;
  },
};

export const Markdown = memo(function Markdown({ text, streaming }: { text: string; streaming?: boolean }) {
  const deferred = useDeferredValue(text);
  return (
    <div className={"md" + (streaming ? " caret-host" : "")}>
      <ReactMarkdown remarkPlugins={plugins} rehypePlugins={rehype} components={components}>{streaming ? deferred : text}</ReactMarkdown>
    </div>
  );
});
