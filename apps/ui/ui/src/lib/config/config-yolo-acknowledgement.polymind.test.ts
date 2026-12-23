// S2-38: turning YOLO on from Settings > Advanced asks for the same acknowledgement as the coding panel.
import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";
import {
  requestConfigWithYoloAcknowledgement,
  YOLO_NOT_ACKNOWLEDGED,
} from "./config-yolo-acknowledgement.ts";

function refusal() {
  return Object.assign(new Error("YOLO approves every action including dangerous ones"), {
    details: { code: YOLO_NOT_ACKNOWLEDGED },
  });
}

/** A fake server that, like config.rs check_yolo_ack, refuses a YOLO write without acknowledgeYolo. */
function fakeServer() {
  const calls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const request = vi.fn(async (method: string, params?: unknown) => {
    const p = params as Record<string, unknown>;
    calls.push({ method, params: p });
    if (String(p.raw).includes('"yolo":true') && p.acknowledgeYolo !== true) {
      throw refusal();
    }
    return { ok: true, hash: "h2" };
  });
  return { calls, client: { request } as never };
}

describe("YOLO from Settings > Advanced (S2-38)", () => {
  const raw = JSON.stringify({ polymind: { autoApprove: { yolo: true } } });

  it("asks, and resends with acknowledgeYolo only after the user agrees", async () => {
    const { calls, client } = fakeServer();
    const confirm = vi.fn(async () => true);
    const ack = await requestConfigWithYoloAcknowledgement(client, "config.set", { raw, baseHash: "h1" }, confirm);
    expect(ack).toEqual({ ok: true, hash: "h2" });
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(calls.map((c) => c.params.acknowledgeYolo)).toEqual([undefined, true]);
    expect(calls[1]).toEqual({ method: "config.set", params: { raw, baseHash: "h1", acknowledgeYolo: true } });
  });

  it("applies nothing when the user keeps asking", async () => {
    const { calls, client } = fakeServer();
    const confirm = vi.fn(async () => false);
    await expect(
      requestConfigWithYoloAcknowledgement(client, "config.patch", { raw, baseHash: "h1" }, confirm),
    ).rejects.toMatchObject({ details: { code: YOLO_NOT_ACKNOWLEDGED } });
    expect(calls).toHaveLength(1);
  });

  it("never asks for other writes or other errors", async () => {
    const { calls, client } = fakeServer();
    const confirm = vi.fn(async () => true);
    const plain = JSON.stringify({ polymind: { autoApprove: { yolo: false } } });
    await requestConfigWithYoloAcknowledgement(client, "config.set", { raw: plain, baseHash: "h1" }, confirm);
    const failing = { request: vi.fn(async () => Promise.reject(new Error("conflict"))) } as never;
    await expect(requestConfigWithYoloAcknowledgement(failing, "config.set", { raw }, confirm)).rejects.toThrow(
      "conflict",
    );
    expect(confirm).not.toHaveBeenCalled();
    expect(calls).toHaveLength(1);
  });

  it("is used by the Settings writes (config.set, config.apply, config.patch)", () => {
    const source = readFileSync(new URL("./config-gateway-operations.ts", import.meta.url), "utf8");
    expect(source).toMatch(/requestConfigWithYoloAcknowledgement<ConfigWriteAck>\(\s*client,\s*mode === "apply" \? "config\.apply" : "config\.set"/);
    expect(source).toContain('requestConfigWithYoloAcknowledgement<ConfigPatchAck>(client, "config.patch"');
  });
});
