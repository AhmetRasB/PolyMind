// Shared fixture for the vitest suite: real WASM module, in-memory relay, fake desktop, a phone identity.
import { FakeDesktop, loadProtoNode, type Proto } from "../../remote-dev/fake-desktop.ts";
import { MemoryRelay } from "../../remote-dev/memory-relay.ts";
import { setProtoForTests, toHex, type ProtoModule } from "./proto.ts";
import type { RemoteTarget } from "./remote-socket.ts";
import type { PhoneIdentity } from "./device.ts";

export async function makeStack(opts: { pairing?: boolean } = {}) {
  const proto = (await loadProtoNode()) as unknown as ProtoModule;
  setProtoForTests(proto);
  const relay = new MemoryRelay(proto as unknown as Proto);

  const dSign = proto.DeviceSigningKey.generate();
  const dKp = proto.Keypair.generate();
  const desktopId = toHex(crypto.getRandomValues(new Uint8Array(16)));
  relay.addDevice(desktopId, "desktop", dSign.publicKey());
  const desktopX = dKp.publicKey();

  const pSign = proto.DeviceSigningKey.generate();
  const pKp = proto.Keypair.generate();
  const phoneId = toHex(crypto.getRandomValues(new Uint8Array(16)));
  relay.addDevice(phoneId, "phone", pSign.publicKey());

  const logs: string[] = [];
  const desktop = new FakeDesktop({
    proto: proto as unknown as Proto,
    relayWsUrl: "ws://relay.test/v1/ws?role=desktop",
    deviceId: desktopId,
    ed25519Seed: dSign.seed(),
    x25519Private: dKp.privateKey(),
    wsFactory: (u) => relay.connect(u),
    log: (l) => logs.push(l),
    name: "Test desktop",
  });
  await desktop.connect();

  const identity: PhoneIdentity = {
    deviceId: phoneId,
    accountId: "a".repeat(32),
    name: "Test phone",
    keys: { ed25519Seed: pSign.seed(), x25519Private: pKp.privateKey() },
    ed25519Pub: pSign.publicKey(),
    x25519Pub: pKp.publicKey(),
  };
  if (!opts.pairing) desktop.knownPhones.add(Buffer.from(identity.x25519Pub).toString("base64url"));

  const target = (): RemoteTarget => ({
    relayWsUrl: "ws://relay.test/v1/ws?role=phone",
    deviceId: phoneId,
    ed25519Seed: identity.keys.ed25519Seed,
    x25519Private: identity.keys.x25519Private,
    desktopId,
    desktopX25519Pub: desktopX,
  });
  return { proto, relay, desktop, identity, target, desktopId, desktopX, desktopEd: dSign.publicKey(), logs, dKp };
}

export const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

export async function waitFor(cond: () => boolean, ms = 3000, step = 5): Promise<void> {
  const t0 = Date.now();
  while (!cond()) {
    if (Date.now() - t0 > ms) throw new Error("waitFor timed out");
    await sleep(step);
  }
}
