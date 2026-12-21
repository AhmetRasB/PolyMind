import { useEffect, useMemo, useState } from "react";
import clsx from "clsx";
import { Activity, AlertTriangle, ArrowDownToLine, ArrowUpFromLine, Gift, Trophy } from "lucide-react";
import { api } from "@/lib/api";
import type { ModelInfo, UsageBucket, UsageRecord, UsageSummary } from "@/lib/types";
import { useTx } from "../hubs-shared/i18n";
import { Chip, EmptyState, PageHeader, StatCard } from "../hubs-shared/ui";
import { fmtNum, useAsync } from "../hubs-shared/util";

type Period = "24h" | "7d" | "30d" | "all";
const MS: Record<Period, number | null> = { "24h": 86_400_000, "7d": 7 * 86_400_000, "30d": 30 * 86_400_000, all: null };

export default function AnalyticsPage() {
  const tx = useTx();
  const [period, setPeriod] = useState<Period>("7d");
  const [sum, setSum] = useState<UsageSummary | null>(null);
  const [recent] = useAsync(() => api.recentUsage(80), [] as UsageRecord[]);
  const [models] = useAsync(() => api.listModels(), [] as ModelInfo[]);
  useEffect(() => {
    const ms = MS[period];
    api.usageSummary({ since: ms ? Date.now() - ms : null, until: null, provider: null, source: null }).then(setSum);
  }, [period]);

  const freeSet = useMemo(() => new Set(models.filter((m) => m.free).map((m) => `${m.provider}/${m.id}`)), [models]);
  const t = sum?.total;
  const errRate = t && t.requests ? (t.errors / t.requests) * 100 : 0;
  const freeReq = sum ? sum.byModel.filter((b) => freeSet.has(b.key)).reduce((a, b) => a + b.requests, 0) : 0;
  const freeShare = t && t.requests ? (freeReq / t.requests) * 100 : 0;
  const top = sum?.byModel[0];

  return (
    <div className="page">
      <PageHeader title={tx("Etkinlik", "Activity")} subtitle={tx("İstek, token ve hız istatistikleri. Tamamı yerelde tutulur.", "Request, token and latency statistics. Everything stays local.")}
        actions={<div className="flex gap-1.5">{(["24h", "7d", "30d", "all"] as Period[]).map((p) => <Chip key={p} active={period === p} onClick={() => setPeriod(p)}>{p === "all" ? tx("Tümü", "All") : p}</Chip>)}</div>} />
      {!sum ? null : t!.requests === 0 ? <EmptyState icon={<Activity size={18} />} title={tx("Bu dönemde etkinlik yok", "No activity in this period")} /> : (
        <div className="space-y-5">
          <div className="grid gap-3 grid-cols-2 lg:grid-cols-3 xl:grid-cols-6">
            <StatCard label={tx("İstekler", "Requests")} value={fmtNum(t!.requests)} icon={<Activity size={14} />} />
            <StatCard label={tx("Girdi tokenı", "Input tokens")} value={fmtNum(t!.inputTokens)} icon={<ArrowDownToLine size={14} />} />
            <StatCard label={tx("Çıktı tokenı", "Output tokens")} value={fmtNum(t!.outputTokens)} icon={<ArrowUpFromLine size={14} />} />
            <StatCard label={tx("Hata oranı", "Error rate")} value={`${errRate.toFixed(1)}%`} sub={`${t!.errors} ${tx("hata", "errors")}`} icon={<AlertTriangle size={14} />} />
            <StatCard label={tx("En çok kullanılan", "Top model")} value={<span className="text-[16px] font-mono">{top?.key.split("/").slice(1).join("/") ?? "—"}</span>} sub={top ? `${top.requests} ${tx("istek", "requests")}` : undefined} icon={<Trophy size={14} />} />
            <StatCard label={tx("Ücretsiz kullanım payı", "Free-usage share")} value={`${freeShare.toFixed(0)}%`} sub={tx("isteklerin ücretsiz/yerel oranı", "of requests on free/local models")} icon={<Gift size={14} />} />
          </div>

          <div className="card p-5"><div className="font-semibold mb-3">{tx("Günlük istekler", "Daily requests")}</div><DailyChart days={sum.byDay} /></div>

          <div className="grid gap-4 lg:grid-cols-2">
            <BarTable title={tx("Modele göre", "By model")} rows={sum.byModel.slice(0, 10)} />
            <BarTable title={tx("Sağlayıcıya göre", "By provider")} rows={sum.byProvider.slice(0, 10)} />
          </div>

          <div className="card overflow-hidden">
            <div className="px-5 py-3 font-semibold border-b border-line">{tx("Son istekler", "Recent requests")}</div>
            <div className="overflow-x-auto">
              <table className="w-full text-[12.5px]">
                <thead className="text-faint text-left"><tr className="border-b border-line">{[tx("Zaman", "Time"), "Model", tx("Kaynak", "Source"), tx("Token (g/ç)", "Tokens (in/out)"), "TTFT", tx("Süre", "Duration"), ""].map((h, i) => <th key={i} className="font-medium px-4 py-2">{h}</th>)}</tr></thead>
                <tbody>
                  {recent.map((r) => (
                    <tr key={r.id} className="border-b border-line/60 last:border-0 hover:bg-elev-2/40">
                      <td className="px-4 py-1.5 text-muted whitespace-nowrap">{new Date(r.createdAt).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" })}</td>
                      <td className="px-4 py-1.5 font-mono">{r.model}</td>
                      <td className="px-4 py-1.5"><span className="badge">{r.source}</span></td>
                      <td className="px-4 py-1.5 text-muted tabular-nums">{fmtNum(r.inputTokens)} / {fmtNum(r.outputTokens)}</td>
                      <td className="px-4 py-1.5 text-muted tabular-nums">{r.ttftMs != null ? `${r.ttftMs} ms` : "—"}</td>
                      <td className="px-4 py-1.5 text-muted tabular-nums">{(r.durationMs / 1000).toFixed(1)} s</td>
                      <td className="px-4 py-1.5">{r.ok ? <span className="badge-free">ok</span> : <span className="badge-err" title={r.error ?? ""}>error</span>}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

function DailyChart({ days }: { days: UsageBucket[] }) {
  const tx = useTx();
  const [hover, setHover] = useState<number | null>(null);
  const W = 900, H = 180, PAD = 4;
  const max = Math.max(1, ...days.map((d) => d.requests));
  const bw = (W - PAD * 2) / Math.max(days.length, 1);
  const h = hover != null ? days[hover] : null;
  return (
    <div className="relative">
      <svg viewBox={`0 0 ${W} ${H + 22}`} className="w-full h-48" onMouseLeave={() => setHover(null)}>
        {[0.25, 0.5, 0.75, 1].map((f) => <line key={f} x1={0} x2={W} y1={H - H * f} y2={H - H * f} stroke="var(--color-line)" strokeDasharray="3 4" opacity={0.6} />)}
        {days.map((d, i) => {
          const errH = (d.errors / max) * H, totH = (d.requests / max) * H;
          const x = PAD + i * bw + bw * 0.14, w = bw * 0.72;
          return (
            <g key={d.key} onMouseEnter={() => setHover(i)}>
              <rect x={PAD + i * bw} y={0} width={bw} height={H + 22} fill="transparent" />
              <rect x={x} y={H - totH} width={w} height={Math.max(totH - errH, 0)} rx={3} fill="var(--color-accent)" opacity={hover === i ? 1 : 0.8} />
              {errH > 0 && <rect x={x} y={H - errH} width={w} height={errH} rx={2} fill="var(--color-err)" opacity={0.85} />}
              {(days.length <= 12 || i % Math.ceil(days.length / 10) === 0) && <text x={x + w / 2} y={H + 15} textAnchor="middle" fontSize={11} fill="var(--color-faint)">{d.key.slice(5)}</text>}
            </g>
          );
        })}
      </svg>
      {h && (
        <div className="absolute top-0 right-0 card px-3 py-2 text-[12px] shadow-lg pointer-events-none">
          <div className="font-medium">{h.key}</div>
          <div className="text-muted">{h.requests} {tx("istek", "requests")} · {h.errors} {tx("hata", "errors")}</div>
          <div className="text-muted">{fmtNum(h.inputTokens)} → {fmtNum(h.outputTokens)} tok</div>
        </div>
      )}
      <div className="flex gap-4 text-[11.5px] text-faint mt-1"><span className="flex items-center gap-1.5"><i className="size-2 rounded-sm bg-accent" />{tx("başarılı", "ok")}</span><span className="flex items-center gap-1.5"><i className="size-2 rounded-sm bg-err" />{tx("hata", "errors")}</span></div>
    </div>
  );
}

function BarTable({ title, rows }: { title: string; rows: UsageBucket[] }) {
  const tx = useTx();
  const max = Math.max(1, ...rows.map((r) => r.requests));
  return (
    <div className="card p-5">
      <div className="font-semibold mb-3">{title}</div>
      <div className="space-y-2">
        {rows.map((r) => (
          <div key={r.key} className="space-y-1">
            <div className="flex items-center text-[12.5px] gap-2"><span className="font-mono truncate flex-1">{r.key}</span><span className="text-muted tabular-nums">{r.requests} {tx("istek", "req")}</span><span className="text-faint tabular-nums w-24 text-right">{fmtNum(r.inputTokens + r.outputTokens)} tok</span></div>
            <div className="h-1.5 rounded bg-elev-2 overflow-hidden flex"><div className="bg-accent" style={{ width: `${((r.requests - r.errors) / max) * 100}%` }} /><div className={clsx("bg-err")} style={{ width: `${(r.errors / max) * 100}%` }} /></div>
          </div>
        ))}
      </div>
    </div>
  );
}
