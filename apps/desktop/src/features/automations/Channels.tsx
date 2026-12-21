import { useState } from "react";
import { Check, ChevronDown, ChevronRight, ExternalLink, Plus, Trash2 } from "lucide-react";
import { api } from "@/lib/api";
import type { AgentProfile, ChannelConfig, ChannelKind, ChannelStatus, ModelInfo, Preset } from "@/lib/types";
import { useTx } from "../hubs-shared/i18n";
import { Dot, EmptyState, Field, KeyInput, ListInput, Modal, ProviderLogo, Select, Toggle } from "../hubs-shared/ui";
import { openExternal, targetToValue, useAsync, valueToTarget } from "../hubs-shared/util";

const KINDS: { id: ChannelKind; name: string; link: string; guide: [string, string]; secretLabel: string; extra?: { key: string; label: string }[] }[] = [
  { id: "telegram", name: "Telegram", link: "https://t.me/BotFather", secretLabel: "Bot token", guide: ["1) Telegram'da @BotFather'ı açın, /newbot yazın. 2) Verilen token'ı aşağı yapıştırın. 3) Botunuza mesaj atın; eşleştirme kodu burada görünür, onaylayın.", "1) Open @BotFather in Telegram and send /newbot. 2) Paste the token below. 3) Message your bot; a pairing code shows up here — approve it."] },
  { id: "discord", name: "Discord", link: "https://discord.com/developers/applications", secretLabel: "Bot token", guide: ["1) Developer Portal'da uygulama oluşturun, Bot sekmesinden token alın ve MESSAGE CONTENT intent'ini açın. 2) Botu sunucunuza davet edin. 3) Token'ı yapıştırın.", "1) Create an application in the Developer Portal, copy the bot token and enable the MESSAGE CONTENT intent. 2) Invite the bot to your server. 3) Paste the token."] },
  { id: "slack", name: "Slack", link: "https://api.slack.com/apps", secretLabel: "Bot token (xoxb-…)", extra: [{ key: "app_token", label: "App-level token (xapp-…)" }], guide: ["1) api.slack.com/apps'de uygulama oluşturun, Socket Mode'u açın. 2) Bot token ve app-level token'ı alın. 3) Uygulamayı çalışma alanına kurun.", "1) Create an app at api.slack.com/apps and enable Socket Mode. 2) Grab the bot token and the app-level token. 3) Install the app to your workspace."] },
  { id: "webhook", name: "Webhook", link: "", secretLabel: "Shared secret (optional)", guide: ["Gelen POST isteklerini kabul eden genel bir uç nokta. İstek gövdesi ajana mesaj olarak iletilir.", "A generic endpoint accepting inbound POSTs. The request body is forwarded to the agent as a message."] },
];

export default function Channels() {
  const tx = useTx();
  const [list, reload] = useAsync(() => api.listChannels(), [] as ChannelStatus[]);
  const [add, setAdd] = useState<ChannelKind | null>(null);
  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-[13px] text-muted mr-2">{tx("Kanal ekle:", "Add channel:")}</span>
        {KINDS.map((k) => <button key={k.id} className="btn-secondary !h-8" onClick={() => setAdd(k.id)}><Plus size={13} />{k.name}</button>)}
      </div>
      {list.length === 0 ? <EmptyState title={tx("Bağlı kanal yok", "No channels connected")} hint={tx("Telegram, Discord, Slack veya webhook ile ajanınıza her yerden ulaşın.", "Reach your agent from anywhere via Telegram, Discord, Slack or a webhook.")} /> : (
        <div className="space-y-3">{list.map((c) => <ChannelCard key={c.config.id} c={c} reload={reload} />)}</div>
      )}
      {add && <NewChannel kind={add} onClose={() => setAdd(null)} onSaved={async () => { setAdd(null); await reload(); }} />}
    </div>
  );
}

function useTargets() {
  const [agents] = useAsync(() => api.listAgents(), [] as AgentProfile[]);
  const [models] = useAsync(() => api.listModels(), [] as ModelInfo[]);
  const [presets] = useAsync(() => api.listPresets(), [] as Preset[]);
  return [{ value: "auto", label: "Auto" }, { value: "auto:free", label: "Auto (free)" }, ...agents.map((g) => ({ value: `agent:${g.id}`, label: `@${g.handle}` })), ...presets.map((p) => ({ value: `preset:${p.slug}`, label: `Preset · ${p.name}` })), ...models.map((m) => ({ value: `model:${m.provider}/${m.id}`, label: `${m.provider}/${m.id}` }))];
}

function ChannelCard({ c, reload }: { c: ChannelStatus; reload: () => Promise<void> }) {
  const tx = useTx();
  const [open, setOpen] = useState(false);
  const [cfg, setCfg] = useState<ChannelConfig>(c.config);
  const [secret, setSecret] = useState("");
  const opts = useTargets();
  const k = KINDS.find((x) => x.id === cfg.kind)!;
  const val = cfg.agentProfileId ? `agent:${cfg.agentProfileId}` : cfg.target ? targetToValue(cfg.target) : "auto";
  const save = async (next: ChannelConfig = cfg, sec: string | null = secret || null) => { await api.saveChannel(next, sec); setSecret(""); await reload(); };
  return (
    <div className="card">
      <div className="flex items-center gap-3 px-4 py-3 cursor-pointer" onClick={() => setOpen(!open)}>
        {open ? <ChevronDown size={14} className="text-faint" /> : <ChevronRight size={14} className="text-faint" />}
        <ProviderLogo name={k.name} id={cfg.kind} />
        <div className="flex-1 min-w-0"><div className="font-medium">{c.config.name}</div><div className="text-[12px] text-muted flex items-center gap-2"><Dot color={c.connected ? "ok" : "faint"} />{c.connected ? tx("Bağlı", "Connected") : tx("Bağlı değil", "Disconnected")}<span>·</span>{c.messagesHandled} {tx("mesaj", "messages")}{c.error && <span className="text-err">· {c.error}</span>}</div></div>
        {c.pendingPairings.length > 0 && <span className="badge-warn">{c.pendingPairings.length} {tx("bekleyen eşleştirme", "pending pairing")}</span>}
        <div onClick={(e) => e.stopPropagation()}><Toggle checked={c.config.enabled} onChange={async (v) => { await api.saveChannel({ ...c.config, enabled: v }, null); await reload(); }} /></div>
      </div>
      {c.pendingPairings.length > 0 && (
        <div className="px-4 pb-3 space-y-1.5">
          {c.pendingPairings.map(([code, who]) => (
            <div key={code} className="flex items-center gap-3 rounded-lg bg-warn/10 border border-warn/30 px-3 py-1.5 text-[13px]"><span className="font-mono font-semibold">{code}</span><span className="text-muted flex-1">{who}</span><button className="btn-primary !h-7" onClick={async () => { await api.approvePairing(c.config.id, code); await reload(); }}><Check size={13} />{tx("Onayla", "Approve")}</button></div>
          ))}
        </div>
      )}
      {open && (
        <div className="px-4 pb-4 pt-1 space-y-3 border-t border-line">
          <div className="text-[12.5px] text-muted pt-3">{tx(k.guide[0], k.guide[1])}{k.link && <button className="ml-2 text-accent hover:underline inline-flex items-center gap-1" onClick={() => openExternal(k.link)}>{tx("Aç", "Open")} <ExternalLink size={11} /></button>}</div>
          <div className="grid grid-cols-2 gap-3">
            <Field label={tx("Ad", "Name")}><input className="input" value={cfg.name} onChange={(e) => setCfg({ ...cfg, name: e.target.value })} /></Field>
            <Field label={tx("Yanıtlayan ajan / model", "Responding agent / model")}>
              <Select value={val} onChange={(v) => setCfg(v.startsWith("agent:") ? { ...cfg, agentProfileId: v.slice(6), target: null } : { ...cfg, agentProfileId: null, target: valueToTarget(v) })} options={opts} />
            </Field>
            <Field label={k.secretLabel} hint={tx("Boş bırakırsanız mevcut gizli değer korunur.", "Leave empty to keep the stored secret.")}><KeyInput value={secret} onChange={setSecret} /></Field>
            {k.extra?.map((x) => <Field key={x.key} label={x.label}><input className="input font-mono" type="password" value={cfg.settings[x.key] ?? ""} onChange={(e) => setCfg({ ...cfg, settings: { ...cfg.settings, [x.key]: e.target.value } })} /></Field>)}
            <Field label={tx("İzinli gönderenler (allow-from)", "Allowed senders (allow-from)")}><ListInput value={cfg.allowFrom} onChange={(v) => setCfg({ ...cfg, allowFrom: v })} placeholder="@user, 12345" /></Field>
            <label className="flex items-center gap-2 text-[13px] self-end pb-2"><Toggle size="sm" checked={cfg.requireMention} onChange={(v) => setCfg({ ...cfg, requireMention: v })} />{tx("Grupta bahsedilmesi gerekir", "Require mention in groups")}</label>
          </div>
          <div className="flex justify-between"><button className="btn-ghost !text-err" onClick={async () => { await api.deleteChannel(c.config.id); await reload(); }}><Trash2 size={13} />{tx("Sil", "Delete")}</button><button className="btn-primary" onClick={() => save()}>{tx("Kaydet", "Save")}</button></div>
        </div>
      )}
    </div>
  );
}

function NewChannel({ kind, onClose, onSaved }: { kind: ChannelKind; onClose: () => void; onSaved: () => Promise<void> }) {
  const tx = useTx();
  const k = KINDS.find((x) => x.id === kind)!;
  const [name, setName] = useState(k.name);
  const [secret, setSecret] = useState("");
  const [extra, setExtra] = useState<Record<string, string>>({});
  const create = async () => {
    await api.saveChannel({ id: `ch_${Date.now().toString(36)}`, kind, name, enabled: true, agentProfileId: null, target: { type: "auto", tags: ["free"] }, allowFrom: [], requireMention: kind !== "webhook", settings: extra }, secret || null);
    await onSaved();
  };
  return (
    <Modal open title={`${tx("Kanal ekle", "Add channel")}: ${k.name}`} onClose={onClose} footer={<><button className="btn-ghost" onClick={onClose}>{tx("İptal", "Cancel")}</button><button className="btn-primary" disabled={!name.trim() || (kind !== "webhook" && !secret.trim())} onClick={create}>{tx("Ekle", "Add")}</button></>}>
      <div className="text-[12.5px] text-muted">{tx(k.guide[0], k.guide[1])}</div>
      {k.link && <button className="btn-secondary !h-7 self-start" onClick={() => openExternal(k.link)}>{tx("Kurulum sayfasını aç", "Open setup page")} <ExternalLink size={12} /></button>}
      <Field label={tx("Ad", "Name")}><input className="input" value={name} onChange={(e) => setName(e.target.value)} /></Field>
      <Field label={k.secretLabel}><KeyInput value={secret} onChange={setSecret} /></Field>
      {k.extra?.map((x) => <Field key={x.key} label={x.label}><KeyInput value={extra[x.key] ?? ""} onChange={(v) => setExtra({ ...extra, [x.key]: v })} /></Field>)}
    </Modal>
  );
}
