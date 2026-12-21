import { describe, expect, it } from "vitest";
import type { ModelAuthStatusResult } from "../../api/types.ts";
import { buildSidebarAttentionEntries } from "../../components/sidebar-attention-items.ts";

function status(providers: Array<{ provider: string; keys: number; status?: string }>): ModelAuthStatusResult {
  return {
    ts: 1,
    providers: providers.map((p) => ({
      provider: p.provider,
      displayName: p.provider,
      status: p.status ?? (p.keys > 0 ? "static" : "missing"),
      profiles: Array.from({ length: p.keys }, (_, i) => ({
        profileId: `${p.provider}:${i}`,
        type: "api_key",
        status: "static",
      })),
    })),
  } as unknown as ModelAuthStatusResult;
}

describe("sidebar attention (Polymind)", () => {
  it("does not raise one alert per provider the user never configured", () => {
    const providers = Array.from({ length: 30 }, (_, i) => ({ provider: `p${i}`, keys: i === 0 ? 1 : 0 }));
    const entries = buildSidebarAttentionEntries({ modelAuthStatus: status(providers), now: 2 });
    expect(entries).toEqual([]);
  });

  it("shows exactly one gentle hint when no key is configured at all", () => {
    const providers = Array.from({ length: 30 }, (_, i) => ({ provider: `p${i}`, keys: 0 }));
    const entries = buildSidebarAttentionEntries({ modelAuthStatus: status(providers), now: 2 });
    expect(entries).toHaveLength(1);
    expect(entries[0]?.requiresAction).toBe(false);
    expect(entries[0]?.action).toEqual({ kind: "navigate", routeId: "accounts" });
  });

  it("shows nothing before the status has loaded", () => {
    expect(buildSidebarAttentionEntries({ modelAuthStatus: null, now: 2 })).toEqual([]);
  });
});
