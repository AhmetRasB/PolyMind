import { useState } from "react";
import { Bell, Clock, Globe, Hash, MessageSquare, Pencil, Play, Plus, Radio, Trash2, Webhook } from "lucide-react";
import { api } from "@/lib/api";
import type { AgentProfile, Automation, ChannelStatus, Delivery, ModelInfo, Preset, Schedule } from "@/lib/types";
import { useTx } from "../hubs-shared/i18n";
import { EmptyState, Field, Modal, PageHeader, Select, Tabs, Toggle } from "../hubs-shared/ui";
import { fmtTime, targetToValue, useAsync, valueToTarget } from "../hubs-shared/util";
import Channels from "./Channels";
import Gateway from "./Gateway";

export default function AutomationsPage() {
  const tx = useTx();
  const [tab, setTab] = useState<"automations" | "channels" | "gateway">("automations");
  return (
    <div className="page">
      <PageHeader title={tx("Otomasyonlar", "Automations")} subtitle={tx("Zamanlanmış görevler, mesajlaşma kanalları ve yerel API geçidi.", "Scheduled tasks, messaging channels and the local API gateway.")} />
      <Tabs className="mb-5" value={tab} onChange={setTab} tabs={[
        { id: "automations", label: tx("Otomasyonlar", "Automations"), icon: <Clock size={14} /> },
        { id: "channels", label: tx("Kanallar", "Channels"), icon: <MessageSquare size={14} /> },
        { id: "gateway", label: "Gateway", icon: <Radio size={14} /> },
      ]} />
      {tab === "automations" && <AutomationList />}
      {tab === "channels" && <Channels />}
      {tab === "gateway" && <Gateway />}
    </div>
  );
}

export function scheduleSummary(s: Schedule, tx: (a: string, b: string) => string): string {
  switch (s.type) {
    case "cron": return `cron · ${s.expr}`;
    case "every": return tx(`Her ${s.minutes} dk`, `Every ${s.minutes} min`);
    case "at": return `${tx("Bir kez", "Once")} · ${fmtTime(s.atMs)}`;
    case "webhook": return "Webhook";
  }
}

function AutomationList() {
  const tx = useTx();
  const [list, reload] = useAsync(() => api.listAutomations(), [] as Automation[]);
  const [edit, setEdit] = useState<Automation | null>(null);
  const [ran, setRan] = useState<string | null>(null);
  const blank = (): Automation => ({ id: "", name: "", enabled: true, schedule: { type: "cron", expr: "0 9 * * *" }, prompt: "", agentProfileId: null, target: { type: "auto", tags: ["free"] }, cwd: null, delivery: { type: "notification" }, activeHours: null, allowSilent: true, lastRunAt: null, nextRunAt: null, lastResult: null });
  return (
    <div className="space-y-3">
      <div className="flex justify-between items-center gap-4">
        <p className="text-[13px] text-muted max-w-2xl">{tx("Cron, aralık, tek seferlik veya webhook ile tetiklenen ajan görevleri. “NO_REPLY” dönen sessiz çalıştırmalar bildirim üretmez.", "Agent tasks triggered by cron, interval, one-shot or webhook. Silent runs returning “NO_REPLY” produce no notification.")}</p>
        <button className="btn-primary shrink-0" onClick={() => setEdit(blank())}><Plus size={14} />{tx("Yeni otomasyon", "New automation")}</button>
      </div>
      {list.length === 0 ? <EmptyState icon={<Clock size={18} />} title={tx("Otomasyon yok", "No automations")} /> : (
        <div className="card divide-y divide-line">
          {list.map((a) => (
            <div key={a.id} className="px-4 py-3 flex items-center gap-4">
              <div className="size-9 rounded-lg bg-elev-2 grid place-items-center text-muted">{a.schedule.type === "webhook" ? <Webhook size={16} /> : <Clock size={16} />}</div>
              <div className="min-w-0 flex-1">
                <div className="font-medium flex items-center gap-2">{a.name}<span className="badge">{scheduleSummary(a.schedule, tx)}</span>{a.allowSilent && <span className="badge">NO_REPLY</span>}</div>
                <div className="text-[12px] text-muted truncate">{a.prompt}</div>
                <div className="text-[11.5px] text-faint flex gap-3 mt-0.5">
                  <span>{tx("Sonraki", "Next")}: {a.enabled ? fmtTime(a.nextRunAt) : "—"}</span>
                  <span>{tx("Son", "Last")}: {fmtTime(a.lastRunAt)}</span>
                  {a.lastResult && <span className="truncate max-w-xs">→ {a.lastResult}</span>}
                </div>
              </div>
              <DeliveryBadge d={a.delivery} />
              <button className="btn-secondary !h-7" onClick={async () => { setRan(a.id); await api.runAutomationNow(a.id); await reload(); setTimeout(() => setRan(null), 1200); }}><Play size={12} />{ran === a.id ? tx("Çalıştı", "Ran") : tx("Şimdi çalıştır", "Run now")}</button>
              <button className="btn-icon" onClick={() => setEdit(JSON.parse(JSON.stringify(a)))}><Pencil size={14} /></button>
              <button className="btn-icon hover:!text-err" onClick={async () => { await api.deleteAutomation(a.id); await reload(); }}><Trash2 size={14} /></button>
              <Toggle checked={a.enabled} onChange={async (v) => { await api.saveAutomation({ ...a, enabled: v }); await reload(); }} />
            </div>
          ))}
        </div>
      )}
      {edit && <AutomationEditor a={edit} onClose={() => setEdit(null)} onSaved={async () => { setEdit(null); await reload(); }} />}
    </div>
  );
}

function DeliveryBadge({ d }: { d: Delivery }) {
  const icon = d.type === "notification" ? <Bell size={11} /> : d.type === "webhook" ? <Globe size={11} /> : d.type === "channel" ? <Hash size={11} /> : <MessageSquare size={11} />;
  return <span className="badge hidden lg:inline-flex">{icon}{d.type}</span>;
}

const CRON_PRESETS: [string, string, string][] = [
  ["*/15 * * * *", "Her 15 dakika", "Every 15 minutes"], ["0 * * * *", "Her saat başı", "Hourly"], ["0 9 * * *", "Her gün 09:00", "Daily 09:00"],
  ["0 9 * * 1-5", "Hafta içi 09:00", "Weekdays 09:00"], ["0 18 * * 5", "Cuma 18:00", "Friday 18:00"], ["0 0 1 * *", "Ayın ilk günü", "1st of month"],
];

function AutomationEditor({ a: init, onClose, onSaved }: { a: Automation; onClose: () => void; onSaved: () => Promise<void> }) {
  const tx = useTx();
  const [a, setA] = useState(init);
  const [agents] = useAsync(() => api.listAgents(), [] as AgentProfile[]);
  const [models] = useAsync(() => api.listModels(), [] as ModelInfo[]);
  const [presets] = useAsync(() => api.listPresets(), [] as Preset[]);
  const [channels] = useAsync(() => api.listChannels(), [] as ChannelStatus[]);
  const up = (p: Partial<Automation>) => setA((x) => ({ ...x, ...p }));
  const s = a.schedule;
  const sType = s.type;
  const setSType = (t: string) => up({ schedule: t === "cron" ? { type: "cron", expr: "0 9 * * *" } : t === "every" ? { type: "every", minutes: 30 } : t === "at" ? { type: "at", atMs: Date.now() + 3_600_000 } : { type: "webhook" } });
  const d = a.delivery;
  const dType = d.type;
  const setDType = (t: string) => up({ delivery: t === "session" ? { type: "session", sessionId: null } : t === "channel" ? { type: "channel", channelId: channels[0]?.config.id ?? "", to: null } : t === "webhook" ? { type: "webhook", url: "" } : { type: "notification" } });
  const toLocal = (ms: number) => { const dt = new Date(ms - new Date().getTimezoneOffset() * 60000); return dt.toISOString().slice(0, 16); };
  const tgtOpts = [{ value: "auto", label: "Auto" }, { value: "auto:free", label: "Auto (free)" }, ...presets.map((p) => ({ value: `preset:${p.slug}`, label: `Preset · ${p.name}` })), ...models.map((m) => ({ value: `model:${m.provider}/${m.id}`, label: `${m.provider}/${m.id}` }))];
  const agentValue = a.agentProfileId ? `agent:${a.agentProfileId}` : a.target ? targetToValue(a.target) : "auto:free";
  const valid = a.name.trim() && a.prompt.trim();
  return (
    <Modal open title={a.id ? tx("Otomasyonu düzenle", "Edit automation") : tx("Yeni otomasyon", "New automation")} onClose={onClose} width={640}
      footer={<><button className="btn-ghost" onClick={onClose}>{tx("İptal", "Cancel")}</button><button className="btn-primary" disabled={!valid} onClick={async () => { await api.saveAutomation(a); await onSaved(); }}>{tx("Kaydet", "Save")}</button></>}>
      <Field label={tx("Ad", "Name")}><input className="input" value={a.name} onChange={(e) => up({ name: e.target.value })} /></Field>
      <Field label={tx("İstem", "Prompt")}><textarea className="textarea" rows={3} value={a.prompt} onChange={(e) => up({ prompt: e.target.value })} /></Field>
      <div className="grid grid-cols-2 gap-3">
        <Field label={tx("Zamanlama", "Schedule")}><Select value={sType} onChange={setSType} options={[{ value: "cron", label: "Cron" }, { value: "every", label: tx("Her N dakikada", "Every N minutes") }, { value: "at", label: tx("Bir kez", "Once") }, { value: "webhook", label: "Webhook" }]} /></Field>
        {s.type === "cron" && <Field label="Cron"><input className="input font-mono" value={s.expr} onChange={(e) => up({ schedule: { type: "cron", expr: e.target.value } })} /></Field>}
        {s.type === "every" && <Field label={tx("Dakika", "Minutes")}><input className="input" type="number" min={1} value={s.minutes} onChange={(e) => up({ schedule: { type: "every", minutes: Math.max(1, Number(e.target.value) || 1) } })} /></Field>}
        {s.type === "at" && <Field label={tx("Tarih/saat", "Date/time")}><input className="input" type="datetime-local" value={toLocal(s.atMs)} onChange={(e) => up({ schedule: { type: "at", atMs: new Date(e.target.value).getTime() } })} /></Field>}
        {s.type === "webhook" && <div className="text-[12px] text-muted self-end pb-2">{tx("Gateway'deki /hooks/<id> adresine POST ile tetiklenir.", "Triggered by POST to the gateway /hooks/<id>.")}</div>}
      </div>
      {s.type === "cron" && <div className="flex flex-wrap gap-1.5">{CRON_PRESETS.map(([expr, trl, enl]) => <button key={expr} className="badge !h-6 cursor-pointer hover:bg-elev-2 hover:text-fg" onClick={() => up({ schedule: { type: "cron", expr } })}>{tx(trl, enl)}</button>)}</div>}
      <Field label={tx("Çalıştıran", "Run with")}>
        <Select value={agentValue} onChange={(v) => v.startsWith("agent:") ? up({ agentProfileId: v.slice(6), target: null }) : up({ agentProfileId: null, target: valueToTarget(v) })}
          options={[...agents.map((g) => ({ value: `agent:${g.id}`, label: `@${g.handle} · ${g.name}` })), ...tgtOpts]} />
      </Field>
      <Field label={tx("Çalışma klasörü", "Working folder")}><input className="input font-mono" value={a.cwd ?? ""} onChange={(e) => up({ cwd: e.target.value || null })} placeholder="C:\\Projects\\app" /></Field>
      <div className="grid grid-cols-2 gap-3">
        <Field label={tx("Teslimat", "Delivery")}><Select value={dType} onChange={setDType} options={[{ value: "notification", label: tx("Bildirim", "Notification") }, { value: "session", label: tx("Sohbet oturumu", "Chat session") }, { value: "channel", label: tx("Kanal", "Channel") }, { value: "webhook", label: "Webhook" }]} /></Field>
        {d.type === "channel" && <Field label={tx("Kanal", "Channel")}><Select value={d.channelId} onChange={(v) => up({ delivery: { type: "channel", channelId: v, to: d.to } })} options={channels.length ? channels.map((c) => ({ value: c.config.id, label: c.config.name })) : [{ value: "", label: "—" }]} /></Field>}
        {d.type === "webhook" && <Field label="URL"><input className="input font-mono" value={d.url} onChange={(e) => up({ delivery: { type: "webhook", url: e.target.value } })} /></Field>}
      </div>
      <div className="grid grid-cols-2 gap-3">
        <Field label={tx("Aktif saatler", "Active hours")} hint={tx("örn. 09:00-18:00; boş = her zaman", "e.g. 09:00-18:00; empty = always")}><input className="input" value={a.activeHours ?? ""} onChange={(e) => up({ activeHours: e.target.value || null })} placeholder="09:00-18:00" /></Field>
        <label className="flex items-center gap-2 text-[13px] self-end pb-2"><Toggle size="sm" checked={a.allowSilent} onChange={(v) => up({ allowSilent: v })} />{tx("NO_REPLY ise sessiz kal", "Stay silent on NO_REPLY")}</label>
      </div>
    </Modal>
  );
}
