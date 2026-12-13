import { join } from 'node:path'
import { app, BrowserWindow, screen, shell } from 'electron'
import { IPC } from '../shared/ipc-channels.js'

/**
 * ウィンドウの生成と、メイン / ミニの切り替えを受け持つ。
 *
 * 音を鳴らしているのは常にメインウィンドウの <audio> ひとつだけ。
 * ミニプレイヤーに切り替えるときもメインウィンドウは hide() するだけで破棄しないので、
 * 再生が途切れない。ミニ側は IPC 経由で状態を受け取り、操作を送り返すリモコンに徹する。
 */

const PRELOAD = () => join(__dirname, '../preload/index.js')

/**
 * タスクバーとウィンドウ左上に出すアイコン。
 *
 * 指定しなければ exe に埋め込んだアイコンが使われるが、
 * それだとエクスプローラーのアイコンキャッシュに引きずられて古い絵が残ることがある。
 * 実行時に自分で渡せばキャッシュを経由しないので、更新した絵がそのまま出る。
 * 開発中（electron.exe で動かしているとき）に Electron の既定アイコンにならない利点もある。
 *
 * パッケージ後は resources/ に置かれる（electron-builder.yml の extraResources）。
 */
const ICON = () =>
  app.isPackaged
    ? join(process.resourcesPath, process.platform === 'win32' ? 'icon.ico' : 'icon.png')
    : join(app.getAppPath(), 'build', process.platform === 'win32' ? 'icon.ico' : 'icon.png')

const BACKDROP = () => process.platform === 'darwin'
  ? { vibrancy: 'under-window', visualEffectState: 'active' }
  : process.platform === 'win32' ? { backgroundMaterial: 'acrylic' } : {}

/** hide() 中もタイマーを間引かせない（シークバーの更新が飛ぶため） */
const SHARED_WEB_PREFERENCES = () => ({
  preload: PRELOAD(),
  contextIsolation: true,
  nodeIntegration: false,
  sandbox: true,
  backgroundThrottling: false
})

/**
 * ミニプレイヤーの一辺（既定）。
 * 形は正方形のひとつだけで、ジャケットをそのまま窓いっぱいに見せる。
 */
const MINI_SIZE = 384

/** ミニをこれ以上小さくしない一辺 */
const MINI_MIN_SIZE = 240

/**
 * いまの一辺。
 * 手を離した時点で正方形へ戻すとき、「どちらの辺を動かしたのか」を
 * 直前の一辺と比べて見分けるために覚えておく。
 */
let miniSquareSide = MINI_SIZE

/** @type {BrowserWindow|null} */
let mainWindow = null
/** @type {BrowserWindow|null} */
let miniWindow = null


export function getMainWindow() {
  return mainWindow && !mainWindow.isDestroyed() ? mainWindow : null
}

export function getMiniWindow() {
  return miniWindow && !miniWindow.isDestroyed() ? miniWindow : null
}

/*
 * デスクトップの配置では、左のジャケットが「中身の高さいっぱいの正方形」になる。
 * 窓の幅が足りないと正方形が幅で決まって縮み、ジャケットの下に空きが出るので、
 * 幅は「高さ + MAIN_WIDTH_OVER_HEIGHT」以上に保つ（styles/layout.css の --side と同じ式）。
 *   ジャケットの一辺 = 高さ − 上下の余白 8 × 2
 *   幅 = 一辺 + 右の列 480 以上 + カードの間 8 × 3
 *   → 幅 ≥ 高さ − 16 + 504 = 高さ + 488
 * 上下と左右の余白（layout.css の --outer-y / --outer-x、今はどちらも 8）を変えたときは
 * 488 + 2 ×（左右 − 上下）にする。
 */
const MAIN_WIDTH_OVER_HEIGHT = 488

/** 窓の大きさを、ジャケットの下が空かない縦横に直す（直す必要が無ければ何もしない） */
function fitMainWindow(win, { preferWidth = true } = {}) {
  if (win.isDestroyed() || win.isMaximized() || win.isFullScreen()) return
  const { x, y, width, height } = win.getBounds()
  if (width >= height + MAIN_WIDTH_OVER_HEIGHT) return

  const [minWidth, minHeight] = win.getMinimumSize()
  if (preferWidth) {
    // 高さを変えたときは、幅を広げて合わせる
    win.setBounds({ x, y, width: height + MAIN_WIDTH_OVER_HEIGHT, height })
  } else {
    // 幅を狭めたときは、高さを縮めて合わせる
    const next = Math.max(minHeight, width - MAIN_WIDTH_OVER_HEIGHT)
    win.setBounds({ x, y, width: Math.max(minWidth, next + MAIN_WIDTH_OVER_HEIGHT), height: next })
  }
}

export function createMainWindow() {
  mainWindow = new BrowserWindow({
    width: 1300,
    height: 800,
    // 最小のときもジャケットの下が空かない組み合わせ（1068 = 580 + 488）
    minWidth: 1068,
    minHeight: 580,
    show: false,
    icon: ICON(),
    // 本文の下からデスクトップが透けるよう、メインもアクリル素材にする
    ...BACKDROP(),
    backgroundColor: '#00000000',
    /*
     * タイトルバーは自前の面に溶け込ませる。
     * 最小化 / 最大化 / 閉じるも OS には描かせず、ページ側（上部バーの右端）で描く。
     * OS のボタンは窓の右上の角に固定されてしまい、外周のセーフティエリアの内側や
     * ロゴ列の中央（窓の y 20）にそろえられないため。
     * macOS だけは信号機ボタンを残し、ロゴ列の中央にそろう位置へずらす（ボタンの高さは 12）。
     */
    titleBarStyle: 'hidden',
    trafficLightPosition: process.platform === 'darwin' ? { x: 30, y: 14 } : undefined,
    autoHideMenuBar: true,
    webPreferences: SHARED_WEB_PREFERENCES()
  })

  mainWindow.on('ready-to-show', () => mainWindow.show())
  keepBackdropAlive(mainWindow)

  /*
   * 手を離した時点で縦横を直す。ミニプレイヤーと同じく、ドラッグの最中（'will-resize'）には
   * 触らない（Windows では掴んだ辺がカーソルに付いてこなくなるため）。
   * 幅と高さのどちらを動かしたかは、直前の大きさと比べて決める。
   */
  let lastSize = mainWindow.getSize()
  mainWindow.on('resized', () => {
    if (mainWindow.isDestroyed()) return
    const [width, height] = mainWindow.getSize()
    const preferWidth = Math.abs(height - lastSize[1]) >= Math.abs(width - lastSize[0])
    fitMainWindow(mainWindow, { preferWidth })
    lastSize = mainWindow.getSize()
  })
  // 最大化を戻したときに、前の大きさが狭すぎた場合も直す
  mainWindow.on('unmaximize', () => fitMainWindow(mainWindow))

  /*
   * 窓を動かしている間だけ、ページへ知らせる（右上のカードのアイコンを引っ込めるため）。
   * 'move' は動いている間ずっと来るので、来なくなって 250 ms たったら止まったとみなす
   * （'moved' は macOS と Windows でしか来ないため、それだけには頼らない）
   */
  let moving = false
  let moveTimer = null
  const setMoving = (next) => {
    if (next === moving || mainWindow.isDestroyed()) return
    moving = next
    mainWindow.webContents.send(IPC.WINDOW_MOVING, next)
  }
  mainWindow.on('move', () => {
    setMoving(true)
    clearTimeout(moveTimer)
    moveTimer = setTimeout(() => setMoving(false), 250)
  })
  mainWindow.on('moved', () => {
    clearTimeout(moveTimer)
    setMoving(false)
  })
  mainWindow.on('closed', () => {
    mainWindow = null
    getMiniWindow()?.destroy()
  })

  mainWindow.webContents.setWindowOpenHandler(({ url }) => {
    shell.openExternal(url)
    return { action: 'deny' }
  })

  loadRenderer(mainWindow, 'index.html')
  return mainWindow
}

/**
 * 常に手前に出すかどうか。
 * 持ち主はミニ側のピン留めボタンで、ここはその答えを覚えておく置き場。
 * 覚えておかないと、開き直すたびに指定を出し直せない（openMiniPlayer を参照）。
 */
let miniOnTop = true

/** ミニプレイヤーを出してメインを隠す */
export function openMiniPlayer() {
  const main = getMainWindow()
  if (!main) return

  const mini = getMiniWindow() ?? createMiniWindow()
  if (mini.isMinimized()) mini.restore()
  mini.show()
  watchMiniHover()
  main.webContents.send(IPC.WINDOW_MINI_SHOWN, true)
  main.hide()

  /*
   * 最前面の指定は show() のあとに貼り直す。
   *
   * ミニの窓は畳んでも壊さず hide するだけなので、ピン留めの状態を読むミニ側の
   * スクリプトは最初に読み込まれたときしか走らない。つまり二回目以降の切り替えでは
   * 誰も指定を出し直さない。ところが Windows は hide → show のあいだに最前面を
   * 落とすことがあり、そのまま他のアプリの下に潜ってしまう。
   *
   * メインを隠すと Windows は別のアプリを前に出すので、貼り直すのは main.hide()
   * のあと。決め打ちの true ではなく、ピン留めボタンが決めた miniOnTop を使う。
   */
  applyMiniOnTop()
}

export function setMiniAlwaysOnTop(onTop) {
  miniOnTop = Boolean(onTop)
  applyMiniOnTop()
}

function applyMiniOnTop() {
  const mini = getMiniWindow()
  if (!mini) return
  mini.setAlwaysOnTop(miniOnTop, 'floating')
  // 指定を貼り直しただけでは、すでに前にいる窓の下に留まったままのことがある
  if (miniOnTop && mini.isVisible()) mini.moveTop()
}

/*
 * ミニプレイヤーにマウスが入っているかを見張る。
 *
 * ジャケットの面は -webkit-app-region: drag（掴んで窓を動かす領域）なので、
 * その上ではページ側に mouseover が届かない。CSS の :hover に任せると
 * 「操作面そのものに触れたときしか出てこない」ことになってしまう。
 * そこでカーソルの位置を main 側で見て、窓の矩形に入ったかどうかで知らせる。
 *
 * 動くのはミニを出しているあいだだけ。畳んだら止める。
 */
const HOVER_POLL_MS = 120

let hoverTimer = null
let hoverInside = false

function watchMiniHover() {
  stopMiniHoverWatch()
  hoverInside = false

  hoverTimer = setInterval(() => {
    const mini = getMiniWindow()
    if (!mini || !mini.isVisible()) {
      stopMiniHoverWatch()
      return
    }

    const point = screen.getCursorScreenPoint()
    const { x, y, width, height } = mini.getBounds()
    const inside = point.x >= x && point.x < x + width && point.y >= y && point.y < y + height

    if (inside === hoverInside) return
    hoverInside = inside
    mini.webContents.send(IPC.WINDOW_MINI_HOVER, inside)
  }, HOVER_POLL_MS)
}

function stopMiniHoverWatch() {
  if (!hoverTimer) return
  clearInterval(hoverTimer)
  hoverTimer = null

  // 出しっぱなしで畳むと、次に開いたときに出たままになる
  const mini = getMiniWindow()
  if (hoverInside && mini && !mini.isDestroyed()) {
    mini.webContents.send(IPC.WINDOW_MINI_HOVER, false)
  }
  hoverInside = false
}

/** ミニプレイヤーを畳んでメインに戻す */
export function closeMiniPlayer() {
  stopMiniHoverWatch()

  const mini = getMiniWindow()
  if (mini) {
    // 最小化されたまま hide すると次に出したときも畳まれたままになる
    if (mini.isMinimized()) mini.restore()
    mini.hide()
  }

  const main = getMainWindow()
  if (!main) return
  main.webContents.send(IPC.WINDOW_MINI_SHOWN, false)
  main.show()
  main.focus()
}

/**
 * すでに起動しているウィンドウを前に出す。
 * 二重起動を弾いたとき（＝ユーザーはアイコンを押したのに何も起きない）に呼ぶ。
 * ミニプレイヤーに切り替えている最中はそちらを、そうでなければメインを出す。
 */
export function focusExistingWindow() {
  const mini = getMiniWindow()
  const target = mini?.isVisible() ? mini : getMainWindow()
  if (!target) return
  if (target.isMinimized()) target.restore()
  target.show()
  target.focus()
}

function createMiniWindow() {
  miniWindow = new BrowserWindow({
    // 正方形ひとつだけ。大きさは変えられるが、形は変えられない
    width: MINI_SIZE,
    height: MINI_SIZE,
    minWidth: MINI_MIN_SIZE,
    minHeight: MINI_MIN_SIZE,
    show: false,
    frame: false,
    // ミニもタスクバーに出る（skipTaskbar: false）ので、同じアイコンを渡しておく
    icon: ICON(),
    // 自由にリサイズできる。ジャケットで埋まらない余白はレンダラー側が
    // ジャケットの主要色で塗る（mini.js の dominant color 抽出を参照）
    resizable: true,
    maximizable: false,
    fullscreenable: false,
    skipTaskbar: false,
    // 起動直後の既定は手前。以降はピン留めボタンが決めた値をそのまま使う
    alwaysOnTop: miniOnTop,
    // Windows 11 のアクリル。背景を透明にしておくと、デスクトップ側がぼけて透ける
    ...BACKDROP(),
    backgroundColor: '#00000000',
    webPreferences: SHARED_WEB_PREFERENCES()
  })

  miniWindow.setAlwaysOnTop(miniOnTop, 'floating')
  keepBackdropAlive(miniWindow)

  /*
   * ジャケットだけを見せる形なので、大きさを変えても正方形のまま。
   * 縦横が崩れると絵の外側に地の色の帯が出てしまい、狙いから外れる。
   */
  try {
    // OS 側の制約。効けばドラッグ中もずっと正方形のまま動く
    miniWindow.setAspectRatio(1)
  } catch (error) {
    // 効かない環境では下の 'resized' が手を離した時点に戻す
    console.error('[windows] 縦横比を固定できません:', error?.message ?? error)
  }

  /*
   * 正方形に戻す受け皿。
   *
   * ドラッグの最中には触らない。'will-resize' を preventDefault して寸法を
   * 入れ直すやり方は、Windows だとリサイズのループを毎フレーム打ち消すことになり、
   * 掴んだ辺がカーソルに付いてこなくなる。
   *
   * ふだんは setAspectRatio（OS 側の制約）が効いてドラッグ中も正方形のままなので、
   * ここは効かなかったときに手を離した時点で正方形へ戻すための保険。
   */
  miniWindow.on('resized', () => {
    if (miniWindow.isDestroyed()) return

    const { x, y, width, height } = miniWindow.getBounds()
    if (width === height) {
      miniSquareSide = width
      return
    }

    // 動かした辺のほうに合わせる（横を引っ張ったら横、縦なら縦）
    const movedHorizontally =
      Math.abs(width - miniSquareSide) >= Math.abs(height - miniSquareSide)
    const side = Math.max(MINI_MIN_SIZE, movedHorizontally ? width : height)

    miniSquareSide = side
    miniWindow.setBounds({ x, y, width: side, height: side })
  })

  // タスクバーから最小化された場合もメインに戻す
  miniWindow.on('minimize', () => closeMiniPlayer())

  miniWindow.on('closed', () => {
    stopMiniHoverWatch()
    miniWindow = null
    getMainWindow()?.webContents.send(IPC.WINDOW_MINI_SHOWN, false)
  })

  loadRenderer(miniWindow, 'mini.html')
  return miniWindow
}

/**
 * Windows はウィンドウが非アクティブになるとアクリルを切って不透明に落とす。
 * それだと「常に透けていてほしい」という期待に合わないので、
 * フォーカスが外れたタイミングで素材を貼り直して透過を維持する。
 */
function keepBackdropAlive(window) {
  if (process.platform !== 'win32') return
  const reapply = () => {
    if (window.isDestroyed()) return
    try {
      window.setBackgroundMaterial('acrylic')
    } catch {
      // 対応していないプラットフォームでは何もしない
    }
  }
  window.on('blur', reapply)
  window.on('focus', reapply)
  window.on('show', reapply)
}

/** dev では Vite の dev サーバー、本番ではビルド済み HTML を読む */
function loadRenderer(window, page) {
  if (process.env.ELECTRON_RENDERER_URL) {
    window.loadURL(`${process.env.ELECTRON_RENDERER_URL}/${page}`)
  } else {
    window.loadFile(join(__dirname, `../renderer/${page}`))
  }
}
