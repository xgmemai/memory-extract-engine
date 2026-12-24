// cargo build --release --features node, then copy the library to flashmemory-engine.<platform>-<arch>[-libc].node
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "..");
const target = process.argv[2]; // optional rust target triple, e.g. aarch64-unknown-linux-gnu
const args = ["build", "--release", "--features", "node", ...(target ? ["--target", target] : [])];
execFileSync("cargo", args, { cwd: root, stdio: "inherit" });
const dir = path.join(root, "target", ...(target ? [target] : []), "release");
const lib = { linux: "libflashmemory_engine.so", darwin: "libflashmemory_engine.dylib", win32: "flashmemory_engine.dll" }[process.platform];
const t = target ?? "";
const platform = t.includes("linux") ? "linux" : t.includes("darwin") ? "darwin" : t.includes("windows") ? "win32" : process.platform;
const arch = t.startsWith("aarch64") ? "arm64" : t.startsWith("x86_64") ? "x64" : process.arch;
const libc = platform !== "linux" ? "" : t.includes("musl") ? "-musl" : "-gnu";
const out = path.join(root, `flashmemory-engine.${platform}-${arch}${libc}.node`);
fs.copyFileSync(path.join(dir, lib), out);
console.log(`built ${path.relative(root, out)} (${(fs.statSync(out).size / 1e6).toFixed(1)} MB)`);
