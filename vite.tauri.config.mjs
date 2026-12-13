import { fileURLToPath, URL } from 'node:url'
import { defineConfig } from 'vite'

/**
 * Tauri 版の画面。Electron 版と同じ src/renderer をそのまま組む（メインとミニの 2 枚）。
 * 中身（ライブラリ・窓・ファイル）は src-tauri の Rust が受け持つ。
 */
const r = (path) => fileURLToPath(new URL(path, import.meta.url))
export default defineConfig({
  root: r('./src/renderer'),
  base: './',
  define: { __P_ON_MOBILE__: 'false' },
  resolve: { alias: { '@shared': r('./src/shared'), '@': r('./src/renderer/src') } },
  server: { port: 5174, strictPort: true },
  build: {
    target: 'es2022',
    outDir: r('./dist/tauri'),
    emptyOutDir: true,
    rollupOptions: {
      input: { index: r('./src/renderer/index.html'), mini: r('./src/renderer/mini.html') }
    }
  }
})
