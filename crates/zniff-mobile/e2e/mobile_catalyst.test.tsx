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

test("catalyst UIKit capture, VPN disclosure, CA guard & filter sheet", async () => {
  const app = await open("./CatalystPreview.tsx");

  await app.waitFor("Start");
  await app.waitFor("text:/6 flows/");
  await app.waitFor("api.vicanso.dev");
  await app.waitFor("checkout.vicanso.dev");

  const startBox = await app.layout("role:button[Start]");
  expect(startBox).not.toBeNull();
  expect(startBox!.height).toBeGreaterThanOrEqual(28);
  // Capture idle dark shot (shows single solid blue CTA).
  await maybeShot(app, "01-mobile-capture-dark.png");

  // Verify hit_slop expands touch hitbox beyond the 34pt capsule bounds.
  await app.press("role:button[Start]", {
    position: { x: Math.round(startBox!.width / 2), y: -4 },
  });
  await app.waitFor("id:vpn-disclosure-agree");
  await app.wait(200);
  await maybeShot(app, "01b-mobile-vpn-disclosure-dark.png");
  await app.press("id:vpn-disclosure-cancel");
  await app.waitFor("id:vpn-disclosure-agree", { state: "gone" });
  await app.waitFor("Start");

  await app.press("Start");
  await app.waitFor("id:vpn-disclosure-agree");
  await app.press("id:vpn-disclosure-agree");
  await app.waitFor("id:ca-guard-passthrough");
  await app.press("id:ca-guard-passthrough");
  await app.waitFor("Stop");
  await app.waitFor("text:/TLS Passthrough/");
  await app.press("Stop");
  await app.waitFor("Start");

  await app.press("Start");
  await app.waitFor("id:ca-guard-mitm-anyway");
  await app.press("id:ca-guard-mitm-anyway");
  await app.waitFor("Stop");
  await app.press("Stop");
  await app.waitFor("Start");

  await app.press("Filter flows");
  await app.waitFor("Filter");
  await app.wait(200);
  await app.press("Errors");
  await app.wait(150);
  await maybeShot(app, "02-mobile-filter-sheet-dark.png");
  await app.press("Apply");
  await app.waitFor("Filter", { state: "gone" });
  await app.waitFor("checkout.vicanso.dev");
  await app.waitFor("text:/2 \\/ 6 flows/");
  expect(app.shows("api.vicanso.dev")).toBe(false);

  await app.press("text:status:4xx|5xx|err");
  await app.waitFor("Filter");
  await app.press("Reset");
  await app.press("Apply");
  await app.waitFor("api.vicanso.dev");
});

test("catalyst UIKit flow detail tabs, pin, replay modal & LLM view", async () => {
  const app = await open("./CatalystPreview.tsx");

  await app.waitFor("api.vicanso.dev");
  await app.press("api.vicanso.dev >> nth=0");
  await app.waitFor("Overview");
  await app.waitFor("Headers");
  await app.waitFor("Body");
  expect(app.shows("LLM")).toBe(false);
  await app.wait(200);
  await maybeShot(app, "03-mobile-detail-overview-dark.png");

  // Native header pin action toggles pinned state on the selected flow.
  await app.press("id:detail-pin");

  await app.press("Headers");
  await app.wait(150);
  await maybeShot(app, "03b-mobile-detail-headers-dark.png");

  await app.press("Body");
  await app.waitFor("Response");
  await app.wait(200);
  await maybeShot(app, "04-mobile-detail-body-dark.png");

  await app.press("Edit & Resend");
  await app.waitFor("Send");
  await app.wait(200);
  await maybeShot(app, "06-mobile-replay-modal-dark.png");
  await app.press("Cancel");
  await app.waitFor("Send", { state: "gone" });

  await app.back();
  await app.waitFor("Start");

  await app.press("llm.vicanso.dev");
  await app.waitFor("LLM");
  await app.press("LLM");
  await app.waitFor("o4-mini");
  await app.wait(200);
  await maybeShot(app, "05-mobile-detail-llm-dark.png");

  await app.back();
  await app.waitFor("Start");
});

test("catalyst UIKit rules, sync, settings & light theme", async () => {
  const app = await open("./CatalystPreview.tsx");

  await app.waitFor("Start");
  await tapTab(app, 1);
  await app.waitFor("Rule Groups");
  await app.wait(150);
  await maybeShot(app, "07-mobile-rules-dark.png");
  await app.press("Dev CORS");
  await app.press("id:rules-apply");
  await app.waitFor("Rules applied");
  await app.waitFor("Rules applied", { state: "gone", timeout: 5000 });

  await tapTab(app, 2);
  await app.waitFor("Connect to zniff Desktop");
  await app.press("Search Network");
  await app.waitFor("zniff-mac.local");
  await app.waitFor("192.168.1.42:8877");
  await app.wait(150);
  await maybeShot(app, "08-mobile-sync-dark.png");

  await tapTab(app, 3);
  await app.waitFor("HTTPS Certificate");
  await app.waitFor("text:/^zniff CA/");
  for (const mode of ["System", "Light", "Dark"]) {
    const box = await app.layout(`role:radio[${mode}]`);
    expect(box).not.toBeNull();
    expect(box!.width).toBeGreaterThanOrEqual(44);
    expect(box!.height).toBeGreaterThanOrEqual(28);
  }
  await app.press("Light");
  await app.wait(200);
  await maybeShot(app, "09-mobile-settings-light.png");

  await app.press("label:Copy SHA-256 Fingerprint");
  await app.waitFor("Copied SHA-256 fingerprint");
  await app.waitFor("Copied SHA-256 fingerprint", { state: "gone", timeout: 5000 });
  await maybeShot(app, "09a-mobile-settings-top-light.png");
});

test("catalyst UIKit chinese locale & header menu clear dialog", async () => {
  const app = await open("./CatalystPreview.tsx");

  await app.waitFor("Start");
  await tapTab(app, 3);
  await app.waitFor("HTTPS Certificate");
  await app.press("Light");
  await app.press("Language");
  await app.waitFor("简体中文");
  await app.press("简体中文");
  await app.waitFor("HTTPS 证书");
  await tapTab(app, 0);
  await app.waitFor("开始抓包");
  await app.wait(150);
  await maybeShot(app, "10-mobile-zh-light.png");

  await tapTab(app, 3);
  await app.waitFor("HTTPS 证书");
  await app.press("深色");
  await app.wait(150);
  await tapTab(app, 0);
  await app.waitFor("开始抓包");
  await app.wait(150);
  await maybeShot(app, "10b-mobile-zh-dark.png");

  // Note: on Mac Catalyst, nsh-platform-ios 0.11.1 `IOHIDEvent` touch synthesis does not activate
  // Catalyst's AppKit-hosted UIAlertController button; assert the native dialog payload here while
  // mobile_ui.test.tsx (headless/iOS) and Rust `tests_ui.rs` assert the end-to-end clear outcome.
  let seenDialogTitle = "";
  let seenDialogButtons: string[] = [];
  app.onDialog((d) => {
    seenDialogTitle = d.title ?? "";
    seenDialogButtons = d.buttons;
    return "清空";
  });
  await app.press("id:capture-more");
  await app.waitFor("清空会话…");
  await app.press("清空会话…");
  expect(seenDialogTitle).toBe("清空当前会话？");
  expect(seenDialogButtons).toEqual(["取消", "清空"]);
});
