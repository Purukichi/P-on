/**
 * ライブラリのジャケットの縮小版。
 *
 * ジャケットの元の画像は数千 px 四方のこともあり、棚の 100 px ほどの枠に出すたびに
 * 元の大きさのまま絵に戻す（デコードする）ので重い。「もっと見る」で一度に何十枚も見えるようになると、
 * その間の動きがかくついていた。
 *
 * そこで、一度だけ小さく作り直した版（一辺 THUMB_SIZE px）を作って覚えておき、棚ではそれを使う。
 * 作り直しは createImageBitmap に任せる（デコードと縮小を画面の描画とは別の所でやってくれる）。
 * 覚えておくのは開いている間だけ（画面を閉じれば消える）。
 *
 * ジャケットは差し替えるたびに別の名前のファイルになるので、URL をそのまま鍵にしてよい。
 */

/** 棚のジャケットの一辺は 100 px 前後。高精細の画面でもにじまないよう 2 倍強にしておく */
const THUMB_SIZE = 256
/** 同時に作り直す数。多くすると、そのぶん画面の描画と取り合う */
const CONCURRENCY = 2

/** url -> 縮小版の blob: URL（作れなかったときは元の url） */
const done = new Map()
/** url -> 作っている最中の Promise */
const running = new Map()
/** これから作るもの。先頭ほど急ぎ */
const queue = []
let active = 0

/** 縮小版がもうあれば、その URL。無ければ null */
export function thumbnailNow(url) {
  return done.get(url) ?? null
}

/**
 * 縮小版を作って返す。urgent にすると、待っているものより先に作る
 * （いま見えている、またはこれから見えるジャケット）。
 * @returns {Promise<string>} 縮小版の URL（作れなかったときは元の url）
 */
export function thumbnail(url, { urgent = false } = {}) {
  if (done.has(url)) return Promise.resolve(done.get(url))
  const pending = running.get(url)
  if (pending) {
    if (urgent) promote(url)
    return pending.promise
  }

  let resolve
  const promise = new Promise((r) => (resolve = r))
  const job = { url, promise, resolve }
  running.set(url, job)
  if (urgent) queue.unshift(job)
  else queue.push(job)
  pump()
  return promise
}

function promote(url) {
  const index = queue.findIndex((job) => job.url === url)
  if (index > 0) queue.unshift(...queue.splice(index, 1))
}

function pump() {
  while (active < CONCURRENCY && queue.length > 0) {
    const job = queue.shift()
    active += 1
    make(job.url)
      .catch(() => job.url)
      .then((result) => {
        done.set(job.url, result)
        running.delete(job.url)
        job.resolve(result)
        active -= 1
        pump()
      })
  }
}

async function make(url) {
  if (typeof createImageBitmap !== 'function' || typeof OffscreenCanvas !== 'function') return url
  const response = await fetch(url)
  if (!response.ok) return url
  const blob = await response.blob()

  // 幅だけを指定すると、高さは縦横比を保って決まる（大きさを測るために一度デコードし直さずに済む）。
  // 枠は正方形で、はみ出た分は object-fit で切る。ジャケットはほぼ正方形なので幅でそろえれば足りる
  const bitmap = await createImageBitmap(blob, { resizeWidth: THUMB_SIZE, resizeQuality: 'high' })

  const canvas = new OffscreenCanvas(bitmap.width, bitmap.height)
  canvas.getContext('2d').drawImage(bitmap, 0, 0)
  bitmap.close()
  const small = await canvas.convertToBlob({ type: 'image/webp', quality: 0.9 })
  return URL.createObjectURL(small)
}
