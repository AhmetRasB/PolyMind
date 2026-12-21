// Browser-only mock backend so the UI runs without Tauri (`pnpm dev`).
// Handlers are split by owner to avoid edit conflicts:
//   mock-core.ts  -> app, projects, sessions, messages, runs, checkpoints, agents, slash commands
//   mock-hubs.ts  -> providers, models, presets, local runtimes, usage, MCP, media, gateway, channels, automations
import type { AgentEvent } from "./types";
import { handlers as core } from "./mock-core";
import { handlers as hubs } from "./mock-hubs";
import { subscribe } from "./mock-bus";

export type Handler = (args: any) => any | Promise<any>;

export async function mockInvoke<R>(cmd: string, args: Record<string, unknown>): Promise<R> {
  const h: Handler | undefined = (core as Record<string, Handler>)[cmd] ?? (hubs as Record<string, Handler>)[cmd];
  if (!h) {
    console.warn(`[mock] unhandled command: ${cmd}`, args);
    return undefined as R;
  }
  await new Promise((r) => setTimeout(r, 40));
  return (await h(args)) as R;
}

export function mockListen(cb: (e: AgentEvent) => void): () => void {
  return subscribe(cb);
}
