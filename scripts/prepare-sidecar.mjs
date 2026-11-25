#!/usr/bin/env node
// Builds the privileged helper and copies it to the Tauri sidecar name
// `src-tauri/binaries/ncc-daemon-<target-triple>[.exe]`.
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";

const args = process.argv.slice(2);

function valueOf(flag) {
  const index = args.indexOf(flag);
  return index >= 0 ? args[index + 1] : undefined;
}

function hostTriple() {
  const output = execFileSync("rustc", ["-vV"], { encoding: "utf8" });
  const line = output.split("\n").find((entry) => entry.startsWith("host:"));
  if (line === undefined) {
    throw new Error("could not determine the host target triple from rustc -vV");
  }
  return line.slice("host:".length).trim();
}

const target = valueOf("--target");
const triple = target ?? hostTriple();
const profile = args.includes("--debug") ? "debug" : "release";
// Derive the executable suffix from the target triple (not the host) so that
// cross-compiling to a Windows target produces `ncc-daemon-<triple>.exe`.
const extension = triple.includes("windows") ? ".exe" : "";

const cargoArgs = ["build", "-p", "ncc-daemon", "--profile", profile];
if (target !== undefined) {
  cargoArgs.push("--target", target);
}
execFileSync("cargo", cargoArgs, { stdio: "inherit", shell: process.platform === "win32" });

const source = join(
  "target",
  target ?? "",
  profile,
  `ncc-daemon${extension}`,
);
const destinationDir = join("src-tauri", "binaries");
const destination = join(destinationDir, `ncc-daemon-${triple}${extension}`);

mkdirSync(destinationDir, { recursive: true });
copyFileSync(source, destination);
console.log(`sidecar ready: ${destination}`);
