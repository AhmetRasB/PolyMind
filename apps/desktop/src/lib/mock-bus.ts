// In-browser event bus used by the mock backend.
import type { AgentEvent } from "./types";
type Cb = (e: AgentEvent) => void;
const subs = new Set<Cb>();
export function emit(e: AgentEvent) { subs.forEach((s) => s(e)); }
export function subscribe(cb: Cb) { subs.add(cb); return () => { subs.delete(cb); }; }
