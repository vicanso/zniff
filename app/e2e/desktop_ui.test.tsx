import { expect, open, test } from "nsh/test";

type ZniffApp = Awaited<ReturnType<typeof open>>;

async function openZniff(colorScheme: "dark" | "light" = "dark"): Promise<ZniffApp> {
  const app = await open("..", {
    width: 1280,
    height: 800,
    colorScheme,
    locale: "en-US",
    platform: "macos",
  });
  await app.waitFor("Load Sample Traffic");
  await app.waitFor("Summary");
  return app;
}

async function maybeShot(app: ZniffApp, filename: string, winId?: string): Promise<void> {
  const path = `.nsh/ui-e2e-shots/${filename}`;
  try {
    if (winId) {
      await app.window(winId).screenshot(path);
    } else {
      await app.screenshot(path);
    }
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

test("launch chrome, hover tooltip stability, and load sample traffic", async () => {
  const app = await openZniff("dark");

  expect(app.shows("Start")).toBe(true);
  expect(app.shows("Filter")).toBe(true);
  expect(app.shows("More")).toBe(true);
  expect(app.shows("Summary")).toBe(true);
  expect(app.shows("Load Sample Traffic")).toBe(true);
  expect(app.shows("Network")).toBe(true);

  // Real hover tooltip anti-flicker regression: must stay visible cleanly on macOS.
  await app.hover("Summary");
  await app.waitFor("View session summary");
  await app.wait(300);
  expect(app.shows("View session summary")).toBe(true);

  await app.hover("More");
  await app.waitFor("View session summary", { state: "gone" });

  await app.hover("label:Collapse Domains & Apps sidebar");
  await app.waitFor("Collapse sidebar");
  await app.hover("More");
  await app.waitFor("Collapse sidebar", { state: "gone" });

  await maybeShot(app, "01-empty-dark.png");

  await app.press("Load Sample Traffic");
  await app.waitFor("api.zniff.demo");
  await app.waitFor("shop.zniff.demo");
  await app.waitFor("Filtered summary");
  expect(app.texts()).toContain("7");
});

test("sidebar domains filtering, sidebar collapse/expand, and toolbar filter popover", async () => {
  const app = await openZniff("dark");
  await app.press("Load Sample Traffic");
  await app.waitFor("api.zniff.demo");
  await app.waitFor("label:api.zniff.demo");

  // Click sidebar domain entry -> secondary list filter narrows to 3 / 7, toggle again -> 7.
  await app.press("label:api.zniff.demo");
  await app.waitFor("3 / 7");
  await app.press("label:api.zniff.demo");
  await app.waitFor("3 / 7", { state: "gone" });
  expect(app.texts()).toContain("7");

  // Collapse & expand sidebar from title-bar toggle.
  await app.press("label:Collapse Domains & Apps sidebar");
  await app.waitFor("label:Expand Domains & Apps sidebar");
  await app.press("label:Expand Domains & Apps sidebar");
  await app.waitFor("label:Collapse Domains & Apps sidebar");

  // Open toolbar Filter popover -> apply Errors quick chip -> Reset -> Escape.
  await app.press("Filter");
  await app.waitFor("Traffic Filter");
  await app.wait(250);
  await app.press("Errors");
  await app.waitFor("3 / 7");
  await app.waitFor("Reset");
  await app.press("Reset");
  await app.waitFor("3 / 7", { state: "gone" });
  await app.keyboard.press("escape");
  await app.waitFor("Traffic Filter", { state: "gone" });
  expect(app.texts()).toContain("7");
});

test("flow selection, detail inspector sticky bar, keyboard navigation, and summary return", async () => {
  const app = await openZniff("dark");
  await app.press("Load Sample Traffic");
  await app.waitFor("Filtered summary");
  await app.waitFor("api.zniff.demo");

  // Arrow Down selects first sample flow (shop.zniff.demo).
  await app.keyboard.press("down");
  await app.waitFor("Response headers");
  await app.waitFor("Request headers");
  await app.waitFor("text:https://shop.zniff.demo/");
  await app.waitFor("edge-hk-01");

  // Arrow Down moves A -> B (api.zniff.demo/v1/profile JSON + headers).
  await app.keyboard.press("down");
  await app.waitFor("text:https://api.zniff.demo/v1/profile?include=roles&locale=zh-CN");
  await app.waitFor("req_01demo_profile");
  expect(app.shows("text:https://shop.zniff.demo/")).toBe(false);

  await maybeShot(app, "02-detail-dark.png");

  // Pressing Summary returns cleanly to filtered Session Summary.
  await app.press("Summary");
  await app.waitFor("Filtered summary");
  await app.waitFor("req_01demo_profile", { state: "gone" });
});

test("network condition presets lifecycle (footer -> toolbar alert -> clear without crash)", async () => {
  const app = await openZniff("dark");

  await app.press("label:Network conditions");
  await app.waitFor("Network Conditions");
  await app.waitFor("Slow 3G");

  await app.press("Slow 3G");
  await app.waitFor("Network Conditions", { state: "gone" });
  await app.waitUntil(async () => (await app.count("label:Network conditions")) === 2);
  expect(app.shows("Slow 3G")).toBe(true);

  // Open from the toolbar active alert trigger and clear throttling without disposed-signal panic.
  await app.press("label:Network conditions >> nth=0");
  await app.waitFor("No throttling");
  await app.press("No throttling");
  await app.waitFor("No throttling", { state: "gone" });
  await app.waitUntil(async () => (await app.count("label:Network conditions")) === 1);
  expect(app.shows("Network")).toBe(true);
});

test("command palette, shortcuts modal, layout switcher, viewport resize, and light/dark switch", async () => {
  const app = await openZniff("dark");
  await app.press("Load Sample Traffic");
  await app.waitFor("Filtered summary");

  await app.keyboard.press("mod+shift+p");
  await app.waitFor("Focus list filter input");
  await app.keyboard.press("escape");
  await app.waitFor("Focus list filter input", { state: "gone" });

  await app.keyboard.press("mod+/");
  await app.waitFor("Navigation & View");
  await app.keyboard.press("escape");
  await app.waitFor("Navigation & View", { state: "gone" });

  await app.press("More");
  await app.waitFor("label:Top / Bottom split");
  await app.press("label:Top / Bottom split");
  await app.waitFor("label:Top / Bottom split", { state: "gone" });

  await app.press("More");
  await app.waitFor("label:Left / Right split");
  await app.press("label:Left / Right split");
  await app.waitFor("label:Left / Right split", { state: "gone" });

  await app.setViewport(980, 680);
  expect(app.shows("Filter")).toBe(true);
  expect(app.shows("More")).toBe(true);
  expect(app.shows("Summary")).toBe(true);
  await app.setViewport(1280, 800);

  await app.setColorScheme("light");
  await app.wait(200);
  expect(app.shows("Filtered summary")).toBe(true);
  await maybeShot(app, "03-populated-light.png");
  await app.setColorScheme("dark");
});

test("secondary native windows (settings & scripts) and live preferences", async () => {
  const app = await openZniff("dark");

  await app.keyboard.press("mod+,");
  await app.waitUntil(() => app.windowIds().includes("settings"));
  await app.waitFor("Appearance & Language");

  await app.press("Certificate");
  await app.waitFor("HTTPS Root Certificate");

  await app.press("Network & Upstream");
  await app.waitFor("Capture Listener");

  await app.press("Security");
  await app.waitFor("Proxy Access Control");

  await app.press("General");
  await app.waitFor("Appearance & Language");

  // Toggle Reduce transparency on and back off to exercise live material switching.
  await app.press("Reduce transparency");
  await app.wait(100);
  await app.press("Reduce transparency");
  await app.wait(100);

  await maybeShot(app, "04-settings.png", "settings");

  await app.window("settings").pressClose();
  await app.waitUntil(() => !app.windowIds().includes("settings"));

  await app.press("More");
  await app.waitFor("Scripts…");
  await app.press("Scripts…");
  await app.waitUntil(() => app.windowIds().includes("scripts"));
  await app.window("scripts").pressClose();
  await app.waitUntil(() => !app.windowIds().includes("scripts"));
});

test("chinese locale toolbar chrome and active filter pill", async () => {
  const app = await open("..", {
    width: 1280,
    height: 800,
    colorScheme: "dark",
    locale: "zh-CN",
    platform: "macos",
  });
  await app.waitFor("加载示例流量");
  await app.waitFor("统计");
  expect(app.shows("过滤")).toBe(true);
  expect(app.shows("规则")).toBe(true);
  expect(app.shows("脚本")).toBe(true);
  expect(app.shows("更多")).toBe(true);
  expect(app.shows("开始")).toBe(true);

  await app.press("加载示例流量");
  await app.waitFor("api.zniff.demo");

  await app.press("过滤");
  await app.waitFor("流量过滤");
  await app.wait(250);
  await app.press("出错 >> nth=1");
  await app.waitFor("3 / 7");
  await app.keyboard.press("escape");
  await app.waitFor("流量过滤", { state: "gone" });
  await app.wait(150);

  await maybeShot(app, "05-toolbar-zh-dark.png");
});
