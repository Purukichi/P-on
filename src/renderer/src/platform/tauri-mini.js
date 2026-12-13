// ミニプレイヤーの窓の Tauri 版の窓口。Electron では preload が先に window.hamon を入れるので何もしない
import { createTauriApi } from './tauri-api.js'

if (!window.hamon && window.__TAURI__) window.hamon = createTauriApi({ windowKind: 'mini' })
