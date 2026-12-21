// POLYMIND: the Polymind-only part of the Debug page (`polymind.debug.snapshot`): recent request errors, unknown
// methods, log-capture counters and the read-only methods the manual call box may use.
export type DebugRpcError = { ts: number; method: string; code: string; message: string };
export type DebugUnknownMethod = { method: string; count: number; firstAt: number; lastAt: number };

export type PolymindDebugSnapshot = {
  ts: number;
  logs: {
    captureInstalled: boolean;
    buffered: number;
    capacity: number;
    dropped: number;
    levels: Record<string, number>;
  };
  rpc: {
    calls: number;
    failed: number;
    tracked: boolean;
    errors: DebugRpcError[];
    unknownMethods: DebugUnknownMethod[];
  };
  readOnlyMethods: string[];
};

export function parseDebugSnapshot(value: unknown): PolymindDebugSnapshot | null {
  if (typeof value !== "object" || value === null) {
    return null;
  }
  const v = value as Partial<PolymindDebugSnapshot>;
  if (!v.logs || !v.rpc || !Array.isArray(v.readOnlyMethods)) {
    return null;
  }
  return {
    ts: Number(v.ts) || 0,
    logs: {
      captureInstalled: v.logs.captureInstalled === true,
      buffered: Number(v.logs.buffered) || 0,
      capacity: Number(v.logs.capacity) || 0,
      dropped: Number(v.logs.dropped) || 0,
      levels: v.logs.levels ?? {},
    },
    rpc: {
      calls: Number(v.rpc.calls) || 0,
      failed: Number(v.rpc.failed) || 0,
      tracked: v.rpc.tracked === true,
      errors: Array.isArray(v.rpc.errors) ? v.rpc.errors : [],
      unknownMethods: Array.isArray(v.rpc.unknownMethods) ? v.rpc.unknownMethods : [],
    },
    readOnlyMethods: v.readOnlyMethods.filter((m): m is string => typeof m === "string"),
  };
}
