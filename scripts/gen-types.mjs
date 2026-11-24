#!/usr/bin/env node
// Runs `cargo test export_bindings` so ts-rs writes the shared DTOs into src/bindings/.
import { spawnSync } from "node:child_process";

const result = spawnSync(
  "cargo",
  ["test", "-p", "ncc-types", "export_bindings"],
  { stdio: "inherit", shell: process.platform === "win32" },
);

process.exit(result.status ?? 1);
