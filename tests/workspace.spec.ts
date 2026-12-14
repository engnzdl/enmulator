import { expect, test } from "@playwright/test";
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    const devices = ["Atlas", "Delta"].map((display_name, i) => ({
      id: display_name.toLowerCase(),
      display_name,
      status: i ? "booting" : "stopped",
      port: i ? 5554 : 0,
      api_level: 31,
      profile: "Pixel 6",
    }));
    const calls: any[] = [];
    Object.assign(window, {
      calls,
      __TAURI_INTERNALS__: {
        invoke: async (cmd: string, args: any = {}) => {
          calls.push({ cmd, args });
          if (cmd === "list_devices") return devices;
          if (cmd === "get_config")
            return {
              default_abi: "x86_64",
              default_tag: "google_apis",
              default_api_level: 34,
            };
          if (cmd === "list_profiles")
            return [{ name: "Android 12", fingerprint: "a/b/c:12/d/e:f/g" }];
          if (cmd === "list_available_images_cmd")
            return [34, 31].flatMap((api_level) =>
              ["x86_64", "arm64-v8a"].map((abi) => ({
                api_level,
                abi,
                tag: "google_apis",
              })),
            );
          if (cmd === "studio")
            return {
              info: {
                abi: "arm64-v8a",
                sdk: true,
                adb: true,
                emulator: true,
                free: 1024,
              },
              preferences: {},
              storage: [],
              images: [],
              history: [],
            }[args.op];
          if (cmd === "plugin:dialog|message") return "Cancel";
          return null;
        },
      },
    });
  });
  await page.goto("/");
  await expect(page.locator(".device-card")).toHaveCount(2);
});
test("filter and select", async ({ page }) => {
  await page.locator("#search").fill("atl");
  await expect(page.locator(".device-card")).toHaveCount(1);
  await page.locator(".device-card").click();
  await expect(page.locator(".panel-device-name")).toContainText("Atlas");
  await page.screenshot({ path: ".test-results/desktop.png" });
});
test("no boot kill", async ({ page }) => {
  await page.waitForTimeout(5300);
  expect(
    await page.evaluate(() =>
      window.calls.some((x) => x.cmd === "stop_device" || x.args.op === "stop"),
    ),
  ).toBe(false);
});
test("cancel delete", async ({ page }) => {
  await page.locator(".btn-danger").first().click();
  expect(
    await page.evaluate(() =>
      window.calls.some((x) => x.cmd === "plugin:dialog|message"),
    ),
  ).toBe(true);
  expect(
    await page.evaluate(() => window.calls.some((x) => x.args.op === "delete")),
  ).toBe(false);
});
test("profile pins Android release and ARM host", async ({ page }) => {
  await page.getByText("New device", { exact: true }).first().click();
  await page.locator(".profile-card").first().click();
  await page.locator(".modal-actions .btn-primary").click();
  await expect(page.locator(".modal select").first()).toHaveValue("31");
  await expect(page.locator(".modal select").nth(1)).toHaveValue("arm64-v8a");
});
test("workspace and grid", async ({ page }) => {
  await page.getByText("Workspace", { exact: true }).click();
  await expect(page.getByText("Storage & recovery")).toBeVisible();
  await page.getByText("Grid", { exact: true }).click();
  await expect(page.locator("article")).toHaveCount(2);
});
test("settings shortcut, theme and Turkish workspace", async ({ page }) => {
  await page.keyboard.press("Control+,");
  await expect(page.locator(".settings-panel")).toBeVisible();
  await page.locator(".settings-close-btn").click();
  await page.getByTitle("Theme").click();
  await expect(page.locator(".app")).toHaveAttribute("data-theme", "light");
  await page.getByRole("button", { name: "TR", exact: true }).click();
  await expect(page.getByText("Çalışma alanı", { exact: true })).toBeVisible();
  await expect(page.locator(".app")).toHaveAttribute("data-theme", "light");
});
test("management and offline tool states", async ({ page }) => {
  await page.getByText("Manage", { exact: true }).click();
  await expect(page.getByText("Snapshots", { exact: true })).toBeVisible();
  await expect(
    page.locator(".desk button").filter({ hasText: /^save$/ }),
  ).toBeDisabled();
  await page.getByText("Developer", { exact: true }).click();
  await expect(page.getByText("Start the device to continue.")).toBeVisible();
});
test("SDK setup errors leave bundled profiles visible (#10)", async ({
  page,
}) => {
  await page.evaluate(() => {
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    bridge.invoke = (cmd: string, args: unknown) =>
      cmd === "list_available_images_cmd"
        ? Promise.reject("Open Workspace to install command-line tools")
        : invoke(cmd, args);
  });
  await page.getByText("New device", { exact: true }).first().click();
  await expect(page.locator(".error-msg")).toContainText("Open Workspace");
  await expect(page.locator(".profile-card")).toContainText("Android 12");
});

test("repair unpacked SDK tools and retry without losing device name (#10)", async ({
  page,
}) => {
  await page.evaluate(() => {
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    let repaired = false;
    bridge.invoke = async (cmd: string, args: any) => {
      if (cmd === "studio" && args.op === "repair_tools") {
        repaired = true;
        return "SDK tools ready";
      }
      if (!repaired && cmd === "studio" && args.op === "info")
        return { sdk: false, repairTools: true, abi: "arm64-v8a" };
      if (!repaired && cmd === "list_available_images_cmd")
        throw new Error("Unpacked SDK tools found");
      return invoke(cmd, args);
    };
  });
  await page.getByText("New device", { exact: true }).first().click();
  await page.getByPlaceholder("My Device").fill("Ultra_Lab");
  await expect(page.getByRole("button", { name: "Next" })).toBeDisabled();
  await page.getByRole("button", { name: "Repair SDK layout" }).click();
  await expect(page.getByRole("button", { name: "Next" })).toBeEnabled();
  await expect(page.getByPlaceholder("My Device")).toHaveValue("Ultra_Lab");
  await expect(page.locator(".error-msg")).toHaveCount(0);
  await page.getByRole("button", { name: "Next" }).click();
  await expect(page.locator(".modal select").first()).toHaveValue("34");
});

test("incomplete SDK links to package installation without fetching images", async ({
  page,
}) => {
  await page.evaluate(() => {
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    bridge.invoke = async (cmd: string, args: any) =>
      cmd === "studio" && args.op === "info"
        ? { sdk: true, emulator: false, adb: false, abi: "arm64-v8a" }
        : invoke(cmd, args);
  });
  await page.getByText("New device", { exact: true }).first().click();
  await page.getByText("Finish Android SDK setup in Workspace").click();
  await expect(
    page.getByText("Install emulator", { exact: true }),
  ).toBeEnabled();
  expect(
    await page.evaluate(() =>
      (window as any).calls.some(
        (c: any) => c.cmd === "list_available_images_cmd",
      ),
    ),
  ).toBe(false);
});
