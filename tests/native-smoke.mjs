// Launch a disposable library. No Android SDK or existing devices are needed.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, writeFile, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createServer } from "node:net";
import { randomBytes } from "node:crypto";
import assert from "node:assert/strict";
import { setTimeout as sleep } from "node:timers/promises";
const home = await mkdtemp(join(tmpdir(), "enmulator-smoke-"));
const token = randomBytes(32).toString("hex");
const server = createServer();
server.listen(0, "127.0.0.1");
await once(server, "listening");
const { port } = server.address();
await new Promise((resolve) => server.close(resolve));
await writeFile(
  join(home, "config.json"),
  JSON.stringify({
    sdk_path: null,
    devices_dir: "devices",
    api_server_port: port,
    auto_start_api: true,
    default_headless: true,
    default_api_level: 31,
    default_abi: "arm64-v8a",
    default_tag: "google_apis",
    api_token: token,
  }),
  { mode: 0o600 },
);
import { resolve } from "node:path";
const binary = resolve(
  process.argv[2] ??
    "src-tauri/target/release/bundle/macos/Enmulator.app/Contents/MacOS/enmulator",
);
const proc = spawn(binary, [], {
  cwd: home,
  env: { ...process.env, ENMULATOR_HOME: home },
  stdio: "inherit",
});
const closed = once(proc, "close");
try {
  const get = (route, key = token) =>
    fetch("http://127.0.0.1:" + port + "/api/" + route, {
      headers: { "x-api-token": key },
      signal: AbortSignal.timeout(2500),
    });
  let ready = false;
  for (let i = 0; i < 40; i++) {
    await sleep(250);
    assert.equal(proc.exitCode, null, "application exited");
    try {
      const response = await get("devices");
      if (response.ok) {
        assert.deepEqual(await response.json(), []);
        ready = true;
        break;
      }
    } catch (e) {
      if (e.code === "ERR_ASSERTION") throw e;
    }
  }
  assert.ok(ready, "startup timeout");
  assert.equal((await get("devices", "invalid")).ok, false);
  assert.equal(
    (await (await get("openapi.json")).json()).info.version,
    "1.0.0",
  );
  assert.equal((await (await get("profiles")).json()).length, 66);
  assert.ok((await readdir(join(home, "devices"))).includes("library.sqlite"));
  await sleep(1500);
  assert.equal(proc.exitCode, null);
  console.log(
    "Native startup, SQLite, authentication, OpenAPI and 66 bundled profiles passed",
  );
} finally {
  if (proc.exitCode === null) proc.kill("SIGTERM");
  const force = setTimeout(() => proc.kill("SIGKILL"), 4000);
  await closed;
  clearTimeout(force);
  await rm(home, { recursive: true, force: true });
}
