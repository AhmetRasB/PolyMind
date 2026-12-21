// QR scanning with the browser's BarcodeDetector. Not available everywhere (notably older iOS Safari): `canScan()` says so and
// the pairing page then offers paste-the-link and the short code instead. Nothing is uploaded; frames stay in the page.
type Detector = { detect(src: CanvasImageSource): Promise<Array<{ rawValue: string }>> };

export function canScan(): boolean {
  return typeof window !== "undefined" && "BarcodeDetector" in window && !!navigator.mediaDevices?.getUserMedia;
}

export async function startScan(video: HTMLVideoElement, onText: (text: string) => void): Promise<() => void> {
  const Ctor = (window as unknown as { BarcodeDetector: new (o: { formats: string[] }) => Detector }).BarcodeDetector;
  const detector = new Ctor({ formats: ["qr_code"] });
  const stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: { ideal: "environment" } }, audio: false });
  video.srcObject = stream;
  video.setAttribute("playsinline", "true");
  video.muted = true;
  await video.play().catch(() => {});
  let stopped = false;
  const stop = () => {
    stopped = true;
    for (const t of stream.getTracks()) t.stop();
    video.srcObject = null;
  };
  const tick = async () => {
    if (stopped) return;
    try {
      const found = await detector.detect(video);
      const text = found[0]?.rawValue;
      if (text) {
        stop();
        onText(text);
        return;
      }
    } catch {
      /* frame not ready */
    }
    setTimeout(tick, 250);
  };
  void tick();
  return stop;
}
