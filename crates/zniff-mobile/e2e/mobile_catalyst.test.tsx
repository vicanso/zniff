import { expect, open, test } from "nsh/test";

type AttachedApp = Awaited<ReturnType<typeof open>>;

async function maybeShot(app: AttachedApp, filename: string): Promise<void> {
  const path = `.nsh/mobile-ui-shots/${filename}`;
  try {
    await app.screenshot(path);
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    if (
      msg.includes("real platform") ||
      msg.includes("No such file or directory") ||
      msg.includes("cannot find the path")
    ) {
      return;
    }
    throw err;
  }
}

async function tapTab(app: AttachedApp, index: number): Promise<void> {
  const box = await app.layout("id:mobile-tab-bar");
  if (!box) throw new Error("mobile-tab-bar layout missing");
  // iOS 26/27 floating Liquid Glass UITabBar capsule has horizontal side insets (~11% each side).
  const inset = box.width * 0.11;
  const usable = box.width - inset * 2;
  const x = Math.round(inset + (usable * (index + 0.5)) / 4);
  const y = Math.round(box.height / 2);
  await app.press("id:mobile-tab-bar", { position: { x, y } });
}

test(
  "catalyst UIKit capture, filter sheet, detail tabs & replay modal",
  async () => {
    const app = await open("./CatalystPreview.tsx");

    await app.waitFor("Start VPN");
    await app.waitFor("6 flows");
    await app.waitFor("api.vicanso.dev");
    await app.waitFor("checkout.vicanso.dev");

    await app.press("Start VPN");
    await app.waitFor("Stop VPN");
    await app.wait(150);
    await maybeShot(app, "01-mobile-capture-dark.png");
    await app.press("Stop VPN");
    await app.waitFor("Start VPN");

    await app.press("Filter flows… (host: / status: / body:)");
    await app.waitFor("Filter & Facets");
    await app.wait(200);
    await app.press("Errors");
    await app.wait(150);
    await maybeShot(app, "02-mobile-filter-sheet-dark.png");
    await app.press("Apply");
    await app.waitFor("Filter & Facets", { state: "gone" });
    await app.waitFor("checkout.vicanso.dev");
    await app.waitFor("2 / 6 flows");
    expect(app.shows("api.vicanso.dev")).toBe(false);

    await app.press("Filter: status:4xx|5xx|err");
    await app.waitFor("Filter & Facets");
    await app.press("Reset");
    await app.waitFor("api.vicanso.dev");

    await app.press("api.vicanso.dev >> nth=0");
    await app.waitFor("Overview");
    await app.waitFor("Headers");
    await app.waitFor("Body");
    await app.waitFor("LLM");
    await app.wait(200);
    await maybeShot(app, "03-mobile-detail-overview-dark.png");

    await app.press("Headers");
    await app.wait(150);
    await maybeShot(app, "03b-mobile-detail-headers-dark.png");

    await app.press("Body");
    await app.waitFor("Response");
    await app.wait(200);
    await maybeShot(app, "04-mobile-detail-body-dark.png");

    await app.press("Edit & Resend");
    await app.waitFor("Single-flow replay");
    await app.wait(200);
    await maybeShot(app, "06-mobile-replay-modal-dark.png");
    const closeBox = await app.layout("label:Close");
    expect(closeBox).not.toBeNull();
    expect(closeBox!.width).toBeGreaterThanOrEqual(44);
    expect(closeBox!.height).toBeGreaterThanOrEqual(44);
    await app.press("label:Close");
    await app.waitFor("Single-flow replay", { state: "gone" });

    await app.back();
    await app.waitFor("Start VPN");

    await app.press("llm.vicanso.dev");
    await app.waitFor("LLM");
    await app.press("LLM");
    await app.waitFor("o4-mini");
    await app.wait(200);
    await maybeShot(app, "05-mobile-detail-llm-dark.png");

    await app.back();
    await app.waitFor("Start VPN");
  },
  60_000,
);

test(
  "catalyst UIKit tabs, light mode, and chinese locale",
  async () => {
    const app = await open("./CatalystPreview.tsx");

    await tapTab(app, 1);
    await app.waitFor("Rewrite & Filter Rules");
    await app.wait(150);
    await maybeShot(app, "07-mobile-rules-dark.png");

    await tapTab(app, 2);
    await app.waitFor("Pair With Desktop");
    await app.press("Discover LAN");
    await app.waitFor("zniff-mac.local (192.168.1.42:8877)");
    await app.wait(150);
    await maybeShot(app, "08-mobile-sync-dark.png");

    await tapTab(app, 3);
    await app.waitFor("HTTPS Root CA & Trust");
    await app.waitFor("text:/^zniff CA/");
    for (const mode of ["System", "Light", "Dark"]) {
      const box = await app.layout(`role:radio[${mode}]`);
      expect(box).not.toBeNull();
      expect(box!.width).toBeGreaterThanOrEqual(44);
      expect(box!.height).toBeGreaterThanOrEqual(44);
    }
    await app.press("Light");
    await app.wait(200);
    await maybeShot(app, "09-mobile-settings-light.png");

    await app.press("label:Copy SHA-256 Fingerprint");
    await app.waitFor("✓ Copied");
    await app.waitFor("Copied SHA-256 fingerprint");
    await app.waitFor("Copied SHA-256 fingerprint", { state: "gone", timeout: 5000 });

    await app.press("Lang: 中 / EN");
    await app.waitFor("HTTPS 根证书与信任");
    await tapTab(app, 0);
    await app.waitFor("开始抓包");
    await app.wait(150);
    await maybeShot(app, "10-mobile-zh-light.png");
  },
  60_000,
);
