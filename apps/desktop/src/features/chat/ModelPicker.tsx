import { useMemo, useState } from "react";
import { Command } from "cmdk";
import { Brain, ChevronDown, Eye, Sparkles, Wrench, Zap, Cpu } from "lucide-react";
import { useSettings } from "@/lib/store/settings";
import { useT } from "@/lib/i18n";
import { Popover } from "@/components/Popover";
import { cn, targetLabel } from "@/lib/utils";
import type { ModelInfo, RouteTarget } from "@/lib/types";

export const modelRef = (m: ModelInfo) => `${m.provider}/${m.id}`;

export function ModelList({ onPick, multiSelected, includeRouting = true, autoFocus = true }: {
  onPick: (t: RouteTarget, model?: ModelInfo) => void; multiSelected?: string[]; includeRouting?: boolean; autoFocus?: boolean;
}) {
  const t = useT();
  const models = useSettings((s) => s.models);
  const presets = useSettings((s) => s.presets);
  const groups = useMemo(() => {
    const g: Record<string, ModelInfo[]> = {};
    for (const m of models) if (m.outputModalities.includes("text")) (g[m.provider] ??= []).push(m);
    return Object.entries(g).sort((a, b) => a[0].localeCompare(b[0]));
  }, [models]);
  return (
    <Command className="flex flex-col" loop>
      <Command.Input autoFocus={autoFocus} placeholder={t("picker.search")} className="h-10 px-3 bg-transparent outline-none border-b border-line text-[13px] placeholder:text-faint" />
      <Command.List className="max-h-80 overflow-y-auto p-1">
        <Command.Empty className="px-3 py-6 text-center text-[13px] text-muted">{t("picker.noModels")}</Command.Empty>
        {includeRouting && (
          <Command.Group heading={t("picker.special")}>
            <Item value="auto" onSelect={() => onPick({ type: "auto", tags: [] })} icon={<Sparkles size={14} className="text-accent" />} title={t("picker.auto")} sub={t("picker.autoDesc")} />
            <Item value="auto free" onSelect={() => onPick({ type: "auto", tags: ["free"] })} icon={<Zap size={14} className="text-free" />} title={t("picker.autoFree")} sub={t("picker.autoFreeDesc")} />
          </Command.Group>
        )}
        {includeRouting && presets.length > 0 && (
          <Command.Group heading={t("picker.presets")}>
            {presets.map((p) => <Item key={p.slug} value={"preset " + p.name + p.slug} onSelect={() => onPick({ type: "preset", slug: p.slug })} icon={<Sparkles size={14} className="text-accent-2" />} title={p.name} sub={p.description ?? undefined} />)}
          </Command.Group>
        )}
        {groups.map(([prov, list]) => (
          <Command.Group key={prov} heading={prov}>
            {list.map((m) => (
              <Item key={modelRef(m)} value={`${prov} ${m.id} ${m.displayName}`} selected={multiSelected?.includes(modelRef(m))}
                onSelect={() => onPick({ type: "model", model: modelRef(m), fallbacks: [] }, m)}
                icon={m.pricing.type === "local" ? <Cpu size={14} className="text-muted" /> : null}
                title={m.displayName}
                right={<span className="flex items-center gap-1.5 text-faint">
                  {m.capabilities.reasoning && <Brain size={12} />}{m.capabilities.vision && <Eye size={12} />}{m.capabilities.tools && <Wrench size={12} />}
                  {m.free && <span className="badge-free">{t("common.free")}</span>}
                </span>} />
            ))}
          </Command.Group>
        ))}
      </Command.List>
    </Command>
  );
}

function Item({ value, onSelect, icon, title, sub, right, selected }: { value: string; onSelect: () => void; icon?: React.ReactNode; title: string; sub?: string; right?: React.ReactNode; selected?: boolean }) {
  return (
    <Command.Item value={value} onSelect={onSelect} className={cn("flex items-center gap-2 px-2.5 py-1.5 rounded-lg cursor-pointer text-[13px]", selected && "bg-accent/10")}>
      {icon && <span className="shrink-0">{icon}</span>}
      <span className="min-w-0 flex-1"><span className="block truncate">{title}</span>{sub && <span className="block truncate text-[11px] text-faint">{sub}</span>}</span>
      {right}
    </Command.Item>
  );
}

export function ModelPicker({ target, onChange, up = true, compact }: { target: RouteTarget; onChange: (t: RouteTarget) => void; up?: boolean; compact?: boolean }) {
  const [open, setOpen] = useState(false);
  const models = useSettings((s) => s.models);
  const aliases = useSettings((s) => s.settings?.aliases);
  const label = targetLabel(target, models, aliases);
  const free = target.type === "auto" ? target.tags.includes("free") : models.find((m) => target.type === "model" && modelRef(m) === target.model)?.free;
  return (
    <div className="relative">
      <button className={cn("btn-ghost !h-7 !px-2 !text-[12px] gap-1", compact && "!px-1.5")} onClick={() => setOpen((v) => !v)}>
        <Sparkles size={12} className="text-accent" />
        <span className="max-w-40 truncate text-fg">{label}</span>
        {free && <span className="badge-free !h-4 !px-1">free</span>}
        <ChevronDown size={12} />
      </button>
      <Popover open={open} onClose={() => setOpen(false)} up={up} className="w-[340px]">
        <ModelList onPick={(tg) => { onChange(tg); setOpen(false); }} />
      </Popover>
    </div>
  );
}
