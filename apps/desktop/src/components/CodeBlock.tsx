import { useState, type ReactNode } from "react";
import { Check, Copy } from "lucide-react";
import { useT } from "@/lib/i18n";

export function CodeBlock({ lang, text, children }: { lang: string; text: string; children?: ReactNode }) {
  const t = useT();
  const [ok, setOk] = useState(false);
  return (
    <div className="codeblock">
      <div className="codeblock-head">
        <span>{lang || "text"}</span>
        <button
          className="btn-ghost !h-6 !px-1.5 !text-[11px]"
          onClick={() => { navigator.clipboard?.writeText(text); setOk(true); setTimeout(() => setOk(false), 1400); }}
        >
          {ok ? <Check size={12} /> : <Copy size={12} />}{ok ? t("common.copied") : t("common.copy")}
        </button>
      </div>
      <pre><code className={"hljs" + (lang ? ` language-${lang}` : "")}>{children ?? text}</code></pre>
    </div>
  );
}
