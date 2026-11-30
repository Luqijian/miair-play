#!/usr/bin/env node
// CI 守卫：源码比 dist 新则失败（防「服务器 dist 陈旧」根因复发，见 TODO §1.1）。
import { statSync, readdirSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url)); // webui/scripts/
const distIndex = join(root, "..", "dist", "index.html");
let distTime;
try {
  distTime = statSync(distIndex).mtimeMs;
} catch {
  console.error("check-dist: webui/dist/index.html 不存在，请先 npm run build 并提交产物");
  process.exit(1);
}
const sources = [join(root, "..", "src"), join(root, "..", "index.html"), join(root, "..", "vite.config.ts"), join(root, "..", "package.json")];
let stale = false;
for (const p of sources) {
  const st = statSync(p);
  if (st.isDirectory()) {
    const walk = (d) => {
      for (const e of readdirSync(d, { withFileTypes: true })) {
        const full = join(d, e.name);
        if (e.isDirectory()) walk(full);
        else if (statSync(full).mtimeMs > distTime) {
          console.error(`check-dist: ${full} 比 dist 新`);
          stale = true;
        }
      }
    };
    walk(p);
  } else if (st.mtimeMs > distTime) {
    console.error(`check-dist: ${p} 比 dist 新`);
    stale = true;
  }
}
if (stale) {
  console.error("check-dist: 源码比 webui/dist 新，请 npm run build 后提交 dist（或在本机构建后同步）");
  process.exit(1);
}
console.log("check-dist: dist 与源码一致");
