/**
 * Invariants from `.github/RELEASE.md`: single app version, Tauri config consistency.
 * Run before every publish build via `node scripts/check-package-cargo-version.mjs`.
 */
import { readFileSync } from "node:fs";

const pkg = JSON.parse(readFileSync("package.json", "utf-8"));
const cargo = readFileSync("Cargo.toml", "utf-8");
const tauriPath = "src-tauri/tauri.conf.json";
const tauri = JSON.parse(readFileSync(tauriPath, "utf-8"));
// Splitting on line-start `[` isolates each section body, so a `[` inside a
// value cannot bleed the match across sections.
const cargoVersion = cargo
  .split(/^\[/m)
  .find((section) => section.startsWith("workspace.package]"))
  ?.match(/^version\s*=\s*"([^"]+)"/m)?.[1];

if (cargoVersion == null) {
  console.error(
    "Could not find version under [workspace.package] in Cargo.toml",
  );
  process.exit(1);
}

if (pkg.version !== cargoVersion) {
  console.error(
    `Version mismatch: package.json "${pkg.version}" !== Cargo.toml [workspace.package] "${cargoVersion}"`,
  );
  process.exit(1);
}

if (tauri.version !== "../package.json") {
  console.error(
    `${tauriPath}: "version" must be "../package.json" so the app version matches package.json (see .github/RELEASE.md). Got: ${JSON.stringify(tauri.version)}`,
  );
  process.exit(1);
}

// `tauri build` refuses to run when the tauri crate and @tauri-apps/api differ
// in major.minor. v5.2.0's publish failed on exactly that (crate 2.12.7, api
// 2.13.0) after a Renovate group landed only its npm half, which every PR check
// missed. Compares the resolved versions, as the Tauri CLI does.
const crateVersion = readFileSync("Cargo.lock", "utf-8").match(
  /^name = "tauri"\nversion = "([^"]+)"/m,
)?.[1];
const apiVersion = readFileSync("pnpm-lock.yaml", "utf-8").match(
  /^ {6}'@tauri-apps\/api':\n {8}specifier: .+\n {8}version: (\S+)/m,
)?.[1];

if (crateVersion == null || apiVersion == null) {
  console.error(
    `Could not read resolved versions: tauri crate in Cargo.lock (${crateVersion}), @tauri-apps/api in pnpm-lock.yaml (${apiVersion})`,
  );
  process.exit(1);
}

const majorMinor = (version) => version.split(".").slice(0, 2).join(".");
if (majorMinor(crateVersion) !== majorMinor(apiVersion)) {
  console.error(
    `Tauri version mismatch: tauri crate ${crateVersion} vs @tauri-apps/api ${apiVersion}; \`tauri build\` needs the same major.minor. Update both together.`,
  );
  process.exit(1);
}

console.log(
  `Release invariants OK: app version ${pkg.version} (package.json, Cargo workspace, Tauri via ${tauriPath}), tauri ${crateVersion} / @tauri-apps/api ${apiVersion}`,
);
