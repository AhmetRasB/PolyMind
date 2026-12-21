// Outgoing flow control for one relay session (docs/REMOTE_CONTRACTS.md 2.9 item 8):
//  * 1 MiB cap on queued, not yet sent bytes (the relay closes the session with OVERLOADED beyond its own 1 MiB queue);
//  * relay rate limit is 20 frames/s sustained with bursts of 100, so we pace below that with a token bucket.

export const SEND_QUEUE_LIMIT = 1024 * 1024;

export type QueueItem = { msg: Uint8Array; frames?: Uint8Array[]; next: number };

export class SendQueue {
  private items: QueueItem[] = [];
  private bytes = 0;
  constructor(private readonly limit = SEND_QUEUE_LIMIT) {}

  get pendingBytes(): number {
    return this.bytes;
  }
  get length(): number {
    return this.items.length;
  }

  /**
   * A lone message is always admitted (attachments may be up to the 8 MiB message cap); otherwise the sum of queued
   * messages must stay within the limit. `false` means overflow: the caller closes the session and the UI resyncs.
   */
  enqueue(msg: Uint8Array): boolean {
    if (this.items.length > 0 && this.bytes + msg.length > this.limit) return false;
    this.items.push({ msg, next: 0 });
    this.bytes += msg.length;
    return true;
  }

  /** The next frame payload to send, sealing the message lazily with `seal` (nonce order == send order). */
  peek(seal: (msg: Uint8Array) => Uint8Array[]): Uint8Array | undefined {
    const head = this.items[0];
    if (!head) return undefined;
    head.frames ??= seal(head.msg);
    return head.frames[head.next];
  }

  /** Mark the frame returned by `peek` as sent. */
  sent(): void {
    const head = this.items[0];
    if (!head || !head.frames) return;
    head.next++;
    if (head.next >= head.frames.length) {
      this.items.shift();
      this.bytes -= head.msg.length;
    }
  }

  clear(): void {
    this.items = [];
    this.bytes = 0;
  }
}

export class FrameLimiter {
  private tokens: number;
  private last: number;
  constructor(
    private readonly perSec = 15,
    private readonly burst = 40,
    now = 0,
  ) {
    this.tokens = burst;
    this.last = now;
  }
  /** 0 when a frame may be sent now (a token is taken), otherwise the wait in ms. */
  take(now: number): number {
    this.tokens = Math.min(this.burst, this.tokens + ((now - this.last) / 1000) * this.perSec);
    this.last = now;
    if (this.tokens >= 1) {
      this.tokens -= 1;
      return 0;
    }
    return Math.ceil(((1 - this.tokens) / this.perSec) * 1000);
  }
}
