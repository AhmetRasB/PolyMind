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

function num(value: unknown): number {
  const n = Number(value);
  return Number.isFinite(n) ? n : 0;
}

function text(value: unknown): string {
  return typeof value === "string" ? value : value == null ? "" : String(value);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

// Rows are rendered field by field, so a malformed row (null, a string, an object where text is expected) must not reach
// the page: drop rows that are not objects and turn every field into the type the page reads.
function errorRows(value: unknown): DebugRpcError[] {
  return Array.isArray(value)
    ? value.filter(isRecord).map((e) => ({ ts: num(e.ts), method: text(e.method), code: text(e.code), message: text(e.message) }))
    : [];
}

function unknownRows(value: unknown): DebugUnknownMethod[] {
  return Array.isArray(value)
    ? value
        .filter(isRecord)
        .filter((u) => typeof u.method === "string" && u.method !== "")
        .map((u) => ({ method: u.method as string, count: num(u.count), firstAt: num(u.firstAt), lastAt: num(u.lastAt) }))
    : [];
}

function levelCounts(value: unknown): Record<string, number> {
  const out: Record<string, number> = {};
  if (isRecord(value)) {
    for (const [level, count] of Object.entries(value)) {
      out[level] = num(count);
    }
  }
  return out;
}

export function parseDebugSnapshot(value: unknown): PolymindDebugSnapshot | null {
  if (typeof value !== "object" || value === null) {
    return null;
  }
  const v = value as Partial<PolymindDebugSnapshot>;
  if (!isRecord(v.logs) || !isRecord(v.rpc) || !Array.isArray(v.readOnlyMethods)) {
    return null;
  }
  return {
    ts: num(v.ts),
    logs: {
      captureInstalled: v.logs.captureInstalled === true,
      buffered: num(v.logs.buffered),
      capacity: num(v.logs.capacity),
      dropped: num(v.logs.dropped),
      levels: levelCounts(v.logs.levels),
    },
    rpc: {
      calls: num(v.rpc.calls),
      failed: num(v.rpc.failed),
      tracked: v.rpc.tracked === true,
      errors: errorRows(v.rpc.errors),
      unknownMethods: unknownRows(v.rpc.unknownMethods),
    },
    readOnlyMethods: v.readOnlyMethods.filter((m): m is string => typeof m === "string"),
  };
}
