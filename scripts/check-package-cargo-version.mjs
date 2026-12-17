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

// `tauri build` refuses to run when a Tauri crate and its npm package differ in
// major.minor: tauri vs @tauri-apps/api, and each tauri-plugin-<x> vs
// @tauri-apps/plugin-<x>. v5.2.0's publish failed on tauri 2.12.7 vs api 2.13.0,
// v5.2.1's on plugin-dialog and plugin-fs, and no PR check caught either.
// Compares the resolved lockfile versions, as the Tauri CLI does. CRLF is
// normalised because Windows runners check out with core.autocrlf.
const readLock = (path) => readFileSync(path, "utf-8").replaceAll("\r\n", "\n");
const cargoLock = readLock("Cargo.lock");
const npmPairs = [
  ...readLock("pnpm-lock.yaml").matchAll(
    /^ {6}'@tauri-apps\/(api|plugin-[\w-]+)':\n {8}specifier: .+\n {8}version: (\S+)/gm,
  ),
];

if (npmPairs.length === 0) {
  console.error("Could not read any @tauri-apps packages from pnpm-lock.yaml");
  process.exit(1);
}

const majorMinor = (version) => version.split(".").slice(0, 2).join(".");
const checked = [];
const mismatches = [];
for (const [, npmName, npmVersion] of npmPairs) {
  const crate = npmName === "api" ? "tauri" : `tauri-${npmName}`;
  const crateVersion = cargoLock.match(
    new RegExp(`^name = "${crate}"\nversion = "([^"]+)"`, "m"),
  )?.[1];
  if (crateVersion == null) {
    mismatches.push(
      `@tauri-apps/${npmName} ${npmVersion} has no ${crate} crate in Cargo.lock`,
    );
  } else if (majorMinor(crateVersion) !== majorMinor(npmVersion)) {
    mismatches.push(
      `${crate} ${crateVersion} vs @tauri-apps/${npmName} ${npmVersion}`,
    );
  } else {
    checked.push(crate);
  }
}

if (mismatches.length > 0) {
  console.error(
    `Tauri version mismatch; \`tauri build\` needs each crate and npm package on the same major.minor. Update both together:\n  ${mismatches.join("\n  ")}`,
  );
  process.exit(1);
}

console.log(
  `Release invariants OK: app version ${pkg.version} (package.json, Cargo workspace, Tauri via ${tauriPath}); Tauri crate/npm pairs match: ${checked.join(", ")}`,
);
