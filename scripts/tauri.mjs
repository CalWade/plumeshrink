import { existsSync } from "node:fs";
import { join } from "node:path";
import { spawnSync } from "node:child_process";

const env = { ...process.env };
if (!env.PATH.split(":").some(dir => existsSync(join(dir, "cargo")))) {
  const rustup = ["/opt/homebrew/opt/rustup/bin", "/usr/local/opt/rustup/bin"]
    .find(dir => existsSync(join(dir, "cargo")));
  if (rustup) env.PATH = rustup + ":" + env.PATH;
}
env.MACOSX_DEPLOYMENT_TARGET ??= "13.0";
const result = spawnSync("tauri", process.argv.slice(2), { stdio: "inherit", env });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
