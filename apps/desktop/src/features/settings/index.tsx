import { useEffect, useState } from "react";
import clsx from "clsx";
import { AtSign, Bot, Cpu, KeyRound, Settings as Cog, ShieldCheck, Terminal } from "lucide-react";
import { useTx } from "../hubs-shared/i18n";
import Providers from "./Providers";
import { CliAccounts, LocalModels } from "./Accounts";
import { Agents } from "./Agents";
import { Aliases, General, Permissions } from "./Misc";

type TabId = "providers" | "cli" | "local" | "agents" | "aliases" | "permissions" | "general";

export default function SettingsPage({ initialTab }: { initialTab?: string } = {}) {
  const tx = useTx();
  const [tab, setTab] = useState<TabId>((initialTab as TabId) || "providers");
  useEffect(() => {
    const h = (e: Event) => { const t = (e as CustomEvent).detail?.tab; if (t) setTab(t); };
    window.addEventListener("polymind:navigate", h);
    return () => window.removeEventListener("polymind:navigate", h);
  }, []);
  const tabs: { id: TabId; label: string; icon: React.ReactNode }[] = [
    { id: "providers", label: tx("Sağlayıcılar & anahtarlar", "Providers & keys"), icon: <KeyRound size={15} /> },
    { id: "cli", label: tx("Hesaplar (CLI)", "Accounts (CLI)"), icon: <Terminal size={15} /> },
    { id: "local", label: tx("Yerel modeller", "Local models"), icon: <Cpu size={15} /> },
    { id: "agents", label: tx("Ajanlar", "Agents"), icon: <Bot size={15} /> },
    { id: "aliases", label: tx("Takma adlar", "Aliases"), icon: <AtSign size={15} /> },
    { id: "permissions", label: tx("İzinler", "Permissions"), icon: <ShieldCheck size={15} /> },
    { id: "general", label: tx("Genel", "General"), icon: <Cog size={15} /> },
  ];
  return (
    <div className="h-full flex">
      <nav className="w-60 shrink-0 border-r border-line bg-panel/60 p-3 space-y-0.5 overflow-y-auto">
        <div className="px-3 pt-2 pb-3 text-lg font-semibold tracking-tight">{tx("Ayarlar", "Settings")}</div>
        {tabs.map((t) => (
          <button key={t.id} onClick={() => setTab(t.id)} className={clsx("w-full flex items-center gap-2.5 h-9 px-3 rounded-lg text-[13px] transition-colors text-left", tab === t.id ? "bg-elev-2 text-fg font-medium" : "text-muted hover:text-fg hover:bg-elev-2/60")}>
            {t.icon}{t.label}
          </button>
        ))}
      </nav>
      <div className="flex-1 min-w-0 overflow-y-auto px-8 py-6">
        <h1 className="page-title mb-5">{tabs.find((t) => t.id === tab)?.label}</h1>
        {tab === "providers" && <Providers />}
        {tab === "cli" && <CliAccounts />}
        {tab === "local" && <LocalModels />}
        {tab === "agents" && <Agents />}
        {tab === "aliases" && <Aliases />}
        {tab === "permissions" && <Permissions />}
        {tab === "general" && <General />}
      </div>
    </div>
  );
}
