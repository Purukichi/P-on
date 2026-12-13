/**
 * Tauri 版の窓口。Electron の preload（src/preload/index.js）と同じ形の `window.hamon` を、
 * Rust 側のコマンド（src-tauri/src/commands.rs）につないで作る。
 * 画面のコードはこれまでどおり `window.hamon.*` だけを使うので、Electron 版と同じものが動く。
 *
 * tauri.conf.json の withGlobalTauri で入る `window.__TAURI__` だけを使い、npm の依存は足さない。
 */

const T = window.__TAURI__
const invoke = (command, args, options) => T.core.invoke(command, args, options)
const currentWindow = () => T.window.getCurrentWindow()

/** この窓あての知らせ（Rust の emit_to）を受ける。戻り値を呼ぶと解除できる */
function subscribe(event, callback) {
  let unlisten = null
  let disposed = false
  T.webviewWindow
    .getCurrentWebviewWindow()
    .listen(event, ({ payload }) => callback(payload))
    .then((fn) => {
      if (disposed) fn()
      else unlisten = fn
    })
  return () => {
    disposed = true
    unlisten?.()
  }
}

// ---- 落とされたファイル ------------------------------------------------------
// ページ内のドラッグ（棚のカードや曲の行）を生かすため、Tauri のファイルドロップの横取りは切ってある
// （dragDropEnabled: false）。その代わり File から実際の場所は分からないので、
// pathForFile は目印を返しておき、取り込むときに中身を Rust へ渡して一時ファイルに書いてもらう。

const DROPPED = 'tauri-dropped:'
const dropped = new Map()
let droppedSeq = 0

// 画面は拡張子で音源か画像かを見分けるので、目印の末尾には元の名前を残す（tauri-dropped:<番号>/<名前>）
function pathForFile(file) {
  const id = String(++droppedSeq)
  dropped.set(id, file)
  return `${DROPPED}${id}/${file.name}`
}

async function realPath(path) {
  if (typeof path !== 'string' || !path.startsWith(DROPPED)) return path
  const file = dropped.get(path.slice(DROPPED.length).split('/')[0])
  if (!file) return path
  const bytes = new Uint8Array(await file.arrayBuffer())
  return invoke('stage_dropped_file', bytes, { headers: { 'x-file-name': encodeURIComponent(file.name) } })
}

const realPaths = (paths) => Promise.all((Array.isArray(paths) ? paths : [paths]).map(realPath))

// ---- 窓を掴んで動かす ---------------------------------------------------------
// CSS の -webkit-app-region: drag は Electron だけが効かせる。WebView2 でも計算値は読めるので、
// 押された所が drag なら OS の窓移動を始める（ダブルクリックは最大化の切り替え。Windows の作法と同じ）。

// 窓を動かしている間の知らせ。Rust からは動いている間だけ届くので、掴んだ瞬間はここから先に知らせる
const movingListeners = new Set()
let movingNow = false
function setMoving(next) {
  if (next === movingNow) return
  movingNow = next
  for (const listener of movingListeners) listener(next)
}

function onMoving(callback) {
  movingListeners.add(callback)
  return () => movingListeners.delete(callback)
}

function installDragRegions() {
  subscribe('window:moving', (moving) => setMoving(Boolean(moving)))
  document.addEventListener(
    'mousedown',
    (event) => {
      if (event.button !== 0 || !(event.target instanceof Element)) return
      const region = getComputedStyle(event.target).getPropertyValue('-webkit-app-region')
      if (region !== 'drag') return
      event.preventDefault()
      if (event.detail === 2) {
        if (document.documentElement.dataset.window !== 'mini') invoke('window_toggle_maximize')
      } else {
        setMoving(true)
        currentWindow().startDragging()
        // 押しただけで動かさなかったときは Rust から知らせが来ないので、次にポインタが動いたら戻す
        // （OS が窓を動かしている間はページにポインタの出来事が届かない）
        setTimeout(() => document.addEventListener('mousemove', () => setMoving(false), { once: true }), 100)
      }
    },
    true
  )
}

export function createTauriApi({ windowKind = 'main' } = {}) {
  document.documentElement.dataset.window = windowKind
  installDragRegions()

  return {
    platform: 'win32',
    library: {
      snapshot: () => invoke('library_snapshot'),
      import: async (filePaths) => invoke('library_import', { filePaths: await realPaths(filePaths) }),
      pickFiles: () => invoke('library_pick_files'),
      updateTrack: (trackId, patch) => invoke('library_update_track', { trackId, patch: patch ?? {} }),
      setCover: async (trackId, imagePath) =>
        invoke('library_set_cover', { trackId, imagePath: imagePath ? await realPath(imagePath) : null }),
      pickCover: (trackId) => invoke('library_pick_cover', { trackId }),
      setAlbumCover: async (albumName, imagePath) =>
        invoke('library_set_album_cover', { albumName, imagePath: imagePath ? await realPath(imagePath) : null }),
      pickAlbumCover: (albumName) => invoke('library_pick_album_cover', { albumName }),
      setAlbumArtist: (albumName, artist) => invoke('library_set_album_artist', { albumName, artist: artist ?? null }),
      renameAlbum: (oldName, newName) => invoke('library_rename_album', { oldName, newName }),
      setAlbum: (trackIds, albumName) => invoke('library_set_album', { trackIds, albumName: albumName ?? null }),
      setArtist: (trackIds, artist) => invoke('library_set_artist', { trackIds, artist: artist ?? null }),
      reorderTracks: (trackIds) => invoke('library_reorder_tracks', { trackIds }),
      replaceAudio: async (trackId, filePath) =>
        invoke('library_replace_audio', { trackId, filePath: await realPath(filePath) }),
      pickAudio: (trackId) => invoke('library_pick_audio', { trackId }),
      deleteTrack: (trackId) => invoke('library_delete_track', { trackId }),
      openFolder: () => invoke('library_open_folder'),
      chooseLocation: () => invoke('library_choose_location'),
      applyLocation: (path, mode) => invoke('library_apply_location', { path, mode }),
      backfillFormats: () => invoke('library_backfill_formats')
    },

    playlists: {
      create: (name) => invoke('playlist_create', { name: name ?? null }),
      rename: (id, name) => invoke('playlist_rename', { id, name: name ?? null }),
      remove: (id) => invoke('playlist_delete', { id }),
      addTracks: (id, trackIds) => invoke('playlist_add_tracks', { id, trackIds }),
      removeTrack: (id, trackId) => invoke('playlist_remove_track', { id, trackId }),
      reorder: (id, trackIds) => invoke('playlist_reorder', { id, trackIds }),
      setCover: async (id, imagePath) =>
        invoke('playlist_set_cover', { id, imagePath: imagePath ? await realPath(imagePath) : null }),
      pickCover: (id, name) => invoke('playlist_pick_cover', { id, name: name ?? '' })
    },

    confirm: (options) => invoke('confirm', { options: options ?? {} }),

    app: {
      info: () => invoke('app_info'),
      checkUpdate: () => invoke('app_check_update'),
      openPendingFiles: () => invoke('app_open_pending_files'),
      onFilesOpened: (callback) => subscribe('app:files-opened', callback)
    },

    player: {
      publishState: (state) => void invoke('player_publish_state', { state }),
      onState: (callback) => subscribe('player:state', callback),
      sendCommand: (command) => void invoke('player_send_command', { command }),
      onCommand: (callback) => subscribe('player:command', callback),
      requestState: () => void invoke('player_request_state'),
      onStateRequested: (callback) => subscribe('player:request-state', callback)
    },

    windows: {
      openMini: () => void invoke('window_open_mini'),
      closeMini: () => void invoke('window_close_mini'),
      quit: () => void invoke('window_quit'),
      minimize: () => void invoke('window_minimize'),
      toggleMaximize: () => void invoke('window_toggle_maximize'),
      close: () => void invoke('window_close'),
      setMiniAlwaysOnTop: (onTop) => void invoke('window_mini_on_top', { onTop: Boolean(onTop) }),
      onMiniHover: (callback) => subscribe('window:mini-hover', callback),
      onMiniShown: (callback) => subscribe('window:mini-shown', callback),
      onMoving,
      // 最小化 / 最大化 / 閉じるはページ側で描いているので、OS のタイトルバーは使わない
      setTitleBar: () => {}
    },

    pathForFile
  }
}
