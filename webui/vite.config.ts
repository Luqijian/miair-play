import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  // 沙箱环境禁止构建工具递归清空 dist（安全删除 shim 拦截），改为输出后手工清理旧 hash 文件。
  build: { emptyOutDir: false },
  server: { host: "127.0.0.1", port: 5173 },
  preview: { host: "127.0.0.1", port: 4173 },
});
