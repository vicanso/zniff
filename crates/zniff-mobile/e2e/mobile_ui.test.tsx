import { expect, open, test } from "nsh/test";

type MobileApp = Awaited<ReturnType<typeof open>>;

async function openMobile(opts?: {
  colorScheme?: "dark" | "light";
  locale?: string;
  width?: number;
  height?: number;
}): Promise<MobileApp> {
  const colorScheme = opts?.colorScheme ?? "dark";
  const locale = opts?.locale ?? "en-US";
  const app = await open("..", {
    width: opts?.width ?? 393,
    height: opts?.height ?? 852,
    colorScheme,
    locale,
  });
  await app.waitFor(locale.startsWith("zh") ? "开始抓包" : "Start");
  return app;
}

async function maybeShot(app: MobileApp, filename: string): Promise<void> {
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

test("capture tab, VPN toggle, and demo flows (dark)", async () => {
  const app = await openMobile({ colorScheme: "dark" });

  await app.waitFor("text:/6 flows/");
  await app.waitFor("api.vicanso.dev");
  await app.waitFor("checkout.vicanso.dev");

  await app.press("Start");
  await app.waitFor("id:vpn-disclosure-agree");
  await app.press("Cancel");
  await app.waitFor("id:vpn-disclosure-agree", { state: "gone" });
  await app.waitFor("Start");

  await app.press("Start");
  await app.waitFor("id:vpn-disclosure-agree");
  await app.wait(200);
  await maybeShot(app, "01b-mobile-vpn-disclosure-dark.png");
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
  await maybeShot(app, "01-mobile-capture-dark.png");

  await app.press("Stop");
  await app.waitFor("Start");
});

test("filter bottom sheet applies and resets query", async () => {
  const app = await openMobile({ colorScheme: "dark" });

  await app.waitFor("api.vicanso.dev");
  await app.press("Filter flows");
  await app.waitFor("Filter");
  await app.wait(250);

  await app.press("Errors");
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

test("flow detail navigation, body/LLM tabs, and replay sheet", async () => {
  const app = await openMobile({ colorScheme: "dark" });

  await app.press("api.vicanso.dev >> nth=0");
  await app.waitFor("Overview");
  await app.waitFor("Headers");
  await app.waitFor("Body");
  expect(app.shows("LLM")).toBe(false);
  await app.wait(200);
  await maybeShot(app, "03-mobile-detail-overview-dark.png");

  await app.press("Body");
  await app.waitFor("Response");
  await app.wait(200);
  await maybeShot(app, "04-mobile-detail-body-dark.png");

  await app.press("Edit & Resend");
  await app.waitFor("Send");
  await app.wait(200);
  await maybeShot(app, "06-mobile-replay-modal-dark.png");
  await app.keyboard.press("Escape");
  await app.waitFor("Send", { state: "gone" });

  await app.back();
  await app.waitFor("Start");

  await app.press("llm.vicanso.dev");
  await app.waitFor("LLM");
  await app.press("LLM");
  await app.waitFor("o4-mini");
  await app.wait(200);
  await maybeShot(app, "05-mobile-detail-llm-dark.png");
});

test("tabs switcher (rules, sync, settings) and light theme", async () => {
  const app = await openMobile({ colorScheme: "dark" });

  await app.press("Rules");
  await app.waitFor("Rule Groups");
  await app.wait(150);
  await maybeShot(app, "07-mobile-rules-dark.png");

  await app.press("Sync");
  await app.waitFor("Connect to zniff Desktop");
  await app.press("Search Network");
  await app.waitFor("zniff-mac.local");
  await app.waitFor("192.168.1.42:8877");
  await app.wait(150);
  await maybeShot(app, "08-mobile-sync-dark.png");

  await app.press("Settings");
  await app.waitFor("HTTPS Certificate");
  await app.waitFor("text:/^zniff CA/");
  await app.press("Light");
  await app.wait(200);
  await maybeShot(app, "09-mobile-settings-light.png");
});

test("chinese locale mobile shell", async () => {
  const app = await openMobile({ colorScheme: "dark", locale: "zh-CN" });

  await app.waitFor("开始抓包");
  await app.waitFor("规则");
  await app.waitFor("协同");
  await app.waitFor("设置");
  await app.wait(150);
  await maybeShot(app, "10-mobile-zh-dark.png");

  let seenDialogTitle = "";
  app.onDialog((d) => {
    seenDialogTitle = d.title ?? "";
    return "清空";
  });
  await app.press("设置");
  await app.waitFor("清空会话…");
  await app.press("清空会话…");
  expect(seenDialogTitle).toBe("清空当前会话？");
  await app.press("抓包");
  await app.waitFor("暂无抓包记录");
});
