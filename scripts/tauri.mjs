import { existsSync, readFileSync, renameSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";

const env = { ...process.env };
if (!env.PATH.split(":").some((dir) => existsSync(join(dir, "cargo")))) {
  const rustup = [
    "/opt/homebrew/opt/rustup/bin",
    "/usr/local/opt/rustup/bin",
  ].find((dir) => existsSync(join(dir, "cargo")));
  if (rustup) env.PATH = rustup + ":" + env.PATH;
}
env.MACOSX_DEPLOYMENT_TARGET ??= "13.0";
const project = fileURLToPath(new URL("../", import.meta.url));
const args = process.argv.slice(2);
function run(command, args) {
  const result = spawnSync(command, args, {
    stdio: "inherit",
    env,
    cwd: project,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}
const targetIndex = args.findIndex((a) => a === "--target" || a === "-t");
const triple =
  targetIndex >= 0
    ? args[targetIndex + 1]
    : args.find((a) => a.startsWith("--target="))?.slice(9);
const arch = triple
  ? { aarch64: "arm64", x86_64: "x86_64" }[triple.split("-")[0]]
  : process.arch === "arm64"
    ? "arm64"
    : "x86_64";
const bundle = args[0] === "build" && !args.includes("--no-bundle");
if (bundle) {
  if (!arch) throw new Error("Choose a macOS arm64 or x86_64 build target.");
  run("python3", ["scripts/build-media.py", "--arch", arch]);
  args.push(
    "--config",
    JSON.stringify({
      bundle: {
        macOS: {
          files: {
            "Resources/engines": "target/engines-" + arch + "/bundle",
          },
        },
      },
    }),
  );
}
run("tauri", args);
if (bundle) {
  const dir = join(
    project,
    "src-tauri",
    "target",
    triple || "",
    args.includes("--debug") ? "debug" : "release",
    "bundle",
    "dmg",
  );
  if (existsSync(dir)) {
    const { productName, version } = JSON.parse(
      readFileSync(join(project, "src-tauri/tauri.conf.json"), "utf8"),
    );
    const dmg = join(
      dir,
      productName +
        "_" +
        version +
        "_" +
        (arch === "arm64" ? "aarch64" : "x64") +
        ".dmg",
    );
    if (existsSync(dmg)) {
      const dest = join(dir, "Plume-macOS-" + arch + ".dmg");
      renameSync(dmg, dest);
      console.log(dest);
    }
  }
}
