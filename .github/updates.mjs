// Combine the three signatures only after every platform passes its tests.
import { readFileSync, writeFileSync } from "node:fs";
const tag = process.env.GITHUB_REF_NAME;
const { version } = JSON.parse(readFileSync("package.json", "utf8"));
if (tag !== "v" + version)
  throw new Error("Release tag and package version differ");
const platforms = {};
for (const [key, name] of Object.entries({
  "darwin-aarch64": "Enmulator.app.tar.gz",
  "linux-x86_64": "enmulator_amd64.AppImage",
  "windows-x86_64": "Enmulator_x64_en-US.msi",
})) {
  const signature = readFileSync("packages/" + name + ".sig", "utf8").trim();
  if (!signature) throw new Error("Missing signature for " + key);
  platforms[key] = {
    url:
      "https://github.com/" +
      process.env.GITHUB_REPOSITORY +
      "/releases/download/" +
      tag +
      "/" +
      name,
    signature,
  };
}
writeFileSync(
  "packages/latest.json",
  JSON.stringify(
    { version, platforms, pub_date: new Date().toISOString() },
    null,
    2,
  ),
);
