import { Emitter } from '../core/Emitter.js'
import { IMAGE_EXTENSIONS } from '@shared/ipc-channels.js'
import { formatTime } from '../utils/time.js'
import { artistLinks } from './ArtistLinks.js'
import { collect, setMarqueeText } from './dom.js'
import { filePathsFrom, isFileDrag, splitByExtension } from './drag.js'

/**
 * 画面中央〜左：ジャケット、曲情報、シークバー、トランスポート、音量。
 * AudioEngine のイベントを購読して描画するだけで、再生ロジックは持たない。
 *
 * ジャケットは 2 段構え。
 * 大きい枠は「いま鳴っている曲」のもので、左上の札は「その曲が入っている単位」のもの。
 * アルバムの中に単独配信のジャケットを持つ曲が混ざっていても、両方見えるようにしている。
 *
 * events: 'toggle', 'stop', 'next', 'previous', 'repeat', 'shuffle',
 *         'cover-dropped' ({imagePath}), 'cover-request' (ジャケット未設定の枠がクリックされた),
 *         'album-cover-dropped' ({imagePath}), 'album-cover-request' (札への操作),
 *         'edit-names' ({trackId, name, artist}) (ジャケットの札でアルバム名・アルバムのアーティストを書き換えた。
 *                        アルバムに入っていない曲は曲名・アーティスト)
 */
export class NowPlaying extends Emitter {
  #root
  #engine
  #el
  #isScrubbing = false
  /** 音量を数字で入力している最中か */
  #isTypingVolume = false
  #disposers = []

  constructor(root, { engine }) {
    super()
    this.#root = root
    this.#engine = engine
  }

  mount() {
    this.#el = collect(this.#root, [
      'cover-frame',
      'cover-image',
      'cover-peek',
      'cover-peek-text',
      'cover-peek-title',
      'cover-peek-artist',
      'cover-peek-edit',
      'cover-album',
      'cover-album-art',
      'cover-album-image',
      'cover-album-name',
      'cover-album-sub',
      'np-title',
      'np-artist',
      'np-format',
      'np-info',
      'seek',
      'current-time',
      'duration',
      'play-toggle',
      'stop',
      'prev',
      'next',
      'repeat',
      'shuffle',
      'volume',
      'volume-value',
      'volume-entry'
    ])

    this.#bindControls()
    this.#bindVolumeEntry()
    this.#bindCoverDrop()
    this.#bindAlbumChip()
    this.#bindPeek()
    this.#bindEngine()

    this.renderTrack(this.#engine.track)
    this.#renderState(this.#engine.state)
    this.#renderTime({ currentTime: 0, duration: 0, progress: 0 })
    this.#renderVolume(this.#engine.volume)
    return this
  }

  destroy() {
    for (const dispose of this.#disposers) dispose()
    this.#disposers = []
    this.removeAllListeners()
  }

  /** キューの位置に応じて前後ボタンの活性を切り替える */
  setNavigation({ hasPrevious, hasNext }) {
    this.#el.prev.disabled = !hasPrevious
    this.#el.next.disabled = !hasNext
  }

  /** ループの状態を出す。見た目の出し分けは data-repeat を見て CSS が行う */
  renderRepeat(mode) {
    const label =
      mode === 'one' ? 'Repeat one' : mode === 'all' ? 'Repeat all' : 'Repeat off'
    this.#el.repeat.dataset.repeat = mode
    this.#el.repeat.dataset.tip = `${label} (click to change)`
    this.#el.repeat.setAttribute('aria-label', label)
  }

  /** シャッフルの状態を出す。見た目の出し分けは data-shuffle を見て CSS が行う */
  renderShuffle(on) {
    const label = on ? 'Shuffle on' : 'Shuffle off'
    this.#el.shuffle.dataset.shuffle = String(Boolean(on))
    this.#el.shuffle.dataset.tip = `${label} (click to change)`
    this.#el.shuffle.setAttribute('aria-label', label)
  }

  /**
   * ジャケットの上に出す「いま鳴らしている単位」の札。
   * アルバム / プレイリストを鳴らしているときだけ出す。
   *
   * @param {{name: string, sub: string, coverUrl: string|null}|null} context null で消す
   */
  renderContext(context) {
    const chip = this.#el.coverAlbum
    chip.hidden = !context
    if (!context) return

    this.#el.coverAlbumName.textContent = context.name
    this.#el.coverAlbumSub.textContent = context.sub
    this.#el.coverAlbumSub.hidden = !context.sub

    if (context.coverUrl) {
      this.#el.coverAlbumImage.src = context.coverUrl
      this.#el.coverAlbumArt.dataset.empty = 'false'
    } else {
      this.#el.coverAlbumImage.removeAttribute('src')
      this.#el.coverAlbumArt.dataset.empty = 'true'
    }

    chip.dataset.tip = `${context.name}\nClick or drop an image to set the artwork`
  }

  /** ライブラリ更新でジャケットや曲名が変わったときに外から呼ぶ */
  renderTrack(track) {
    const hasTrack = Boolean(track)

    // 長いタイトルは「…」ではなく自動スクロールで全体を見せる
    setMarqueeText(this.#el.npTitle, hasTrack ? track.displayTitle : 'Choose a track')
    // 名前は押せる形にしておく（ArtistPopover がその人の曲を一覧にする）
    this.#el.npArtist.replaceChildren(
      ...artistLinks(hasTrack ? track.artist : null, { fallback: hasTrack ? track.displayArtist : '—' })
    )

    const format = hasTrack ? track.formatSummary : ''
    this.#el.npFormat.textContent = format
    this.#el.npFormat.hidden = format.length === 0
    this.#el.npInfo.dataset.tip = format
    this.#el.npInfo.hidden = format.length === 0

    this.#renderPeek(track)

    if (hasTrack && track.hasCover) {
      this.#el.coverImage.alt = `Artwork of ${track.displayTitle}`
      this.#showCover(track.coverUrl)
    } else {
      this.#coverUrl = null
      this.#el.coverImage.removeAttribute('src')
      this.#el.coverImage.alt = ''
      this.#el.coverFrame.dataset.empty = 'true'
    }

    this.#el.seek.disabled = !hasTrack
    this.#el.playToggle.disabled = !hasTrack
    this.#el.stop.disabled = !hasTrack
  }

  /** いま出している（または出そうとしている）ジャケットの URL */
  #coverUrl = null

  /**
   * 大きいジャケットを差し替える。元の画像は大きいことがあるので、
   * 裏で読み込んで絵に戻し終えて（デコードして）から、一度で入れ替える
   * （そのまま src を変えると、絵に戻している間だけ枠が空いたり、ほかの動きがかくついたりするため）
   */
  #showCover(url) {
    if (url === this.#coverUrl) return
    this.#coverUrl = url
    const loader = new Image()
    loader.decoding = 'async'
    loader.src = url
    loader
      .decode()
      .catch(() => {})
      .then(() => {
        // 待っている間に別の曲へ変わっていたら、何もしない
        if (this.#coverUrl !== url) return
        this.#el.coverImage.src = url
        this.#el.coverFrame.dataset.empty = 'false'
      })
  }

  // ---- DOM -> engine -----------------------------------------------------

  #bindControls() {
    const { playToggle, stop, prev, next, repeat, shuffle, seek, volume } = this.#el

    this.#listen(playToggle, 'click', () => this.emit('toggle'))
    this.#listen(stop, 'click', () => this.emit('stop'))
    this.#listen(prev, 'click', () => this.emit('previous'))
    this.#listen(next, 'click', () => this.emit('next'))
    this.#listen(repeat, 'click', () => this.emit('repeat'))
    this.#listen(shuffle, 'click', () => this.emit('shuffle'))

    // ドラッグ中は timeupdate でつまみが戻らないようにフラグを立てる
    this.#listen(seek, 'pointerdown', () => {
      this.#isScrubbing = true
    })
    this.#listen(seek, 'input', () => {
      const ratio = Number(seek.value)
      this.#setFill(seek, ratio)
      this.#lastFill = null
      this.#el.currentTime.textContent = formatTime(ratio * this.#engine.duration)
    })
    this.#listen(seek, 'change', () => {
      this.#engine.seekToProgress(Number(seek.value))
      this.#isScrubbing = false
    })
    this.#listen(seek, 'pointerup', () => {
      this.#isScrubbing = false
    })

    // 隠れている間は時刻を描いていないので、見えるようになったらすぐ今の位置に合わせる
    this.#listen(document, 'visibilitychange', () => {
      if (document.hidden) return
      this.#lastFill = null
      this.#renderTime({
        currentTime: this.#engine.currentTime,
        duration: this.#engine.duration,
        progress: this.#engine.progress
      })
    })

    this.#listen(volume, 'input', () => {
      this.#engine.volume = Number(volume.value)
    })
  }

  /**
   * 音量の数字を直接入力させる。
   * スライダーだと 1 刻みで狙うのが難しいので、
   * ダブルクリック（キーボードなら Enter / Space）で入力欄に差し替える。
   */
  #bindVolumeEntry() {
    const { volumeValue, volumeEntry } = this.#el

    const open = () => {
      this.#isTypingVolume = true
      volumeEntry.value = String(Math.round(this.#engine.volume * 100))
      volumeValue.hidden = true
      volumeEntry.hidden = false
      volumeEntry.focus()
      volumeEntry.select()
    }

    const close = () => {
      this.#isTypingVolume = false
      volumeEntry.hidden = true
      volumeValue.hidden = false
    }

    const commit = () => {
      // 閉じたあとに blur が飛んでくるので、二度読まないようにする
      if (!this.#isTypingVolume) return
      const parsed = Number(volumeEntry.value.trim())
      close()
      // 数字でなければ黙って元の値のまま閉じる
      if (!Number.isFinite(parsed)) return
      this.#engine.volume = Math.min(Math.max(parsed, 0), 100) / 100
    }

    this.#listen(volumeValue, 'dblclick', open)
    this.#listen(volumeValue, 'keydown', (event) => {
      if (event.key !== 'Enter' && event.key !== ' ') return
      event.preventDefault()
      open()
    })

    this.#listen(volumeEntry, 'blur', commit)
    this.#listen(volumeEntry, 'keydown', (event) => {
      if (event.key === 'Enter') {
        event.preventDefault()
        commit()
      } else if (event.key === 'Escape') {
        event.preventDefault()
        close()
      }
      // Space で再生が切り替わらないよう、入力中のキーは外へ流さない
      event.stopPropagation()
    })
  }

  /**
   * ジャケット枠に画像を落としたら、再生中の「曲」のジャケットとして登録する。
   * アルバムを鳴らしている最中でも曲ごとに設定できるので、
   * 単独配信のジャケットを持つ曲だけ差し替える、といったことができる。
   * アルバム側を変えたいときは左上の札に落とす。
   */
  #bindCoverDrop() {
    const frame = this.#el.coverFrame

    // ジャケットが未設定の枠をクリックしたら、画像選択ダイアログを開いてもらう（曲名の札の上は除く）
    this.#listen(frame, 'click', (event) => {
      if (this.#el.coverPeek.contains(event.target)) return
      if (frame.dataset.empty === 'true') this.emit('cover-request')
    })

    this.#listen(frame, 'dragover', (event) => {
      if (!isFileDrag(event)) return
      event.preventDefault()
      event.stopPropagation()
      event.dataTransfer.dropEffect = 'copy'
      frame.dataset.dropping = 'true'
    })
    this.#listen(frame, 'dragleave', () => {
      frame.dataset.dropping = 'false'
    })
    this.#listen(frame, 'drop', (event) => {
      if (!isFileDrag(event)) return
      event.preventDefault()
      event.stopPropagation()
      frame.dataset.dropping = 'false'
      const [images] = splitByExtension(filePathsFrom(event.dataTransfer), IMAGE_EXTENSIONS)
      if (images.length > 0) this.emit('cover-dropped', { imagePath: images[0] })
    })
  }

  // ---- ジャケットのアルバムの札 ---------------------------------------------

  /**
   * 札に出す中身を曲から引く。アルバム名とアルバムのアーティストは棚の側が知っているので、外（main.js）が差し替える。
   * name / artist は表示、edit は書き換えの欄の初めの値、album はアルバムかどうか。
   * @type {(track: any) => {name: string, artist: string, edit: {name: string, artist: string}, album: boolean}}
   */
  peekInfo = (track) => ({
    name: track.displayTitle,
    artist: track.displayArtist,
    edit: { name: track.title ?? '', artist: track.artist ?? '' },
    album: false
  })

  /** 札に出している曲。書き換えを保存するときの宛先 */
  #peekTrack = null
  /** 書き換えを終える関数。書き換え中だけ入る */
  #finishPeekEdit = null

  #renderPeek(track) {
    // 書き換えの途中で別の曲に変わったら、書きかけは捨てて新しい曲を出す（同じ曲なら書きかけを残す）
    if (this.#finishPeekEdit && track?.id !== this.#peekTrack?.id) this.#finishPeekEdit(false)
    this.#peekTrack = track ?? null
    this.#el.coverPeek.hidden = !track
    if (!track) return
    const info = this.peekInfo(track)
    this.#el.coverPeekTitle.textContent = info.name
    this.#el.coverPeekArtist.textContent = info.artist
  }

  #bindPeek() {
    this.#listen(this.#el.coverPeekEdit, 'click', (event) => {
      event.stopPropagation()
      this.#startPeekEdit()
    })
  }

  /** アルバム名とアルバムのアーティストを入力欄に変える。Enter か札の外へ出たら保存、Esc で取り消し */
  #startPeekEdit() {
    const track = this.#peekTrack
    if (!track || this.#finishPeekEdit) return
    const info = this.peekInfo(track)
    const { coverPeek: peek, coverPeekText: text, coverPeekTitle: title, coverPeekArtist: artist } = this.#el

    const field = (className, label, value, placeholder) => {
      const input = document.createElement('input')
      input.type = 'text'
      input.className = `cover__peek-input ${className}`
      input.value = value
      input.spellcheck = false
      input.setAttribute('aria-label', label)
      if (placeholder) input.placeholder = placeholder
      return input
    }
    const titleInput = info.album
      ? field('cover__peek-input--title', 'Album', info.edit.name, 'Album')
      : field('cover__peek-input--title', 'Title', info.edit.name, 'Title')
    const artistInput = info.album
      ? field('cover__peek-input--artist', 'Album artist', info.edit.artist, 'Album artist')
      : field('cover__peek-input--artist', 'Artist', info.edit.artist, 'Artist')
    const before = { title: titleInput.value.trim(), artist: artistInput.value.trim() }

    text.replaceChildren(titleInput, artistInput)
    peek.dataset.editing = 'true'
    titleInput.focus()
    titleInput.select()

    const onKey = (event) => {
      event.stopPropagation()
      if (event.key === 'Enter') {
        event.preventDefault()
        finish(true)
      } else if (event.key === 'Escape') {
        event.preventDefault()
        finish(false)
      }
    }
    const onFocusOut = (event) => {
      if (event.relatedTarget && peek.contains(event.relatedTarget)) return
      finish(true)
    }

    const finish = (save) => {
      if (this.#finishPeekEdit !== finish) return
      this.#finishPeekEdit = null
      peek.removeEventListener('focusout', onFocusOut)
      const after = { title: titleInput.value.trim(), artist: artistInput.value.trim() }
      text.replaceChildren(title, artist)
      peek.dataset.editing = 'false'
      // 名前は空にしない（空にするとアルバムが外れたり、名前の無い曲になったりするため。main.js でも弾く）
      const changed = (after.title && after.title !== before.title) || after.artist !== before.artist
      if (save && changed) {
        this.emit('edit-names', { trackId: track.id, name: after.title, artist: after.artist })
      }
    }

    titleInput.addEventListener('keydown', onKey)
    artistInput.addEventListener('keydown', onKey)
    peek.addEventListener('focusout', onFocusOut)
    this.#finishPeekEdit = finish
  }

  /** 左上の札。こちらはアルバム / プレイリスト側のジャケットを受け持つ */
  #bindAlbumChip() {
    const chip = this.#el.coverAlbum

    this.#listen(chip, 'click', () => this.emit('album-cover-request'))

    this.#listen(chip, 'dragover', (event) => {
      if (!isFileDrag(event)) return
      event.preventDefault()
      event.stopPropagation()
      event.dataTransfer.dropEffect = 'copy'
      chip.dataset.dropping = 'true'
      // 枠側の「落とせます」表示は引っ込める
      this.#el.coverFrame.dataset.dropping = 'false'
    })

    this.#listen(chip, 'dragleave', (event) => {
      if (chip.contains(event.relatedTarget)) return
      chip.dataset.dropping = 'false'
    })

    this.#listen(chip, 'drop', (event) => {
      if (!isFileDrag(event)) return
      event.preventDefault()
      event.stopPropagation()
      chip.dataset.dropping = 'false'
      const [images] = splitByExtension(filePathsFrom(event.dataTransfer), IMAGE_EXTENSIONS)
      if (images.length > 0) this.emit('album-cover-dropped', { imagePath: images[0] })
    })
  }

  // ---- engine -> DOM -----------------------------------------------------

  #bindEngine() {
    const engine = this.#engine
    this.#disposers.push(
      engine.on('track-change', (track) => this.renderTrack(track)),
      engine.on('state-change', (state) => this.#renderState(state)),
      engine.on('time-update', (time) => this.#renderTime(time)),
      engine.on('volume-change', (value) => this.#renderVolume(value))
    )
  }

  #renderState(state) {
    this.#root.dataset.state = state
    const isPlaying = state === 'playing'
    this.#el.playToggle.dataset.playing = String(isPlaying)
    this.#el.playToggle.setAttribute('aria-label', isPlaying ? 'Pause' : 'Play')
    this.#el.playToggle.dataset.tip = isPlaying ? 'Pause (Space)' : 'Play (Space)'
  }

  /*
   * 再生中は 1 秒に 24 回呼ばれる。毎回そのまま書き込むと、そのたびに文字の組み直し（レイアウト）と
   * 描き直しが起きて CPU を食う。そこで、見た目が変わるときだけ書き込む。
   *   - 時刻の文字は秒が変わったときだけ（1 秒に 1 回）
   *   - バーの塗りは 1/1000 刻みに丸める（1000 px より短いバーなら 1 px 未満の差は見えない）
   * 窓が最小化されている間（document.hidden）は何も描かず、戻ったときにまとめて描く。
   */
  #renderTime({ currentTime, duration, progress }) {
    if (document.hidden) return
    setText(this.#el.duration, formatTime(duration))
    if (this.#isScrubbing) return
    setText(this.#el.currentTime, formatTime(currentTime))
    const fill = Math.round(progress * 1000) / 1000
    if (fill === this.#lastFill) return
    this.#lastFill = fill
    this.#el.seek.value = String(fill)
    this.#setFill(this.#el.seek, fill)
  }

  /** 最後に描いたシークバーの塗り（1/1000 刻み）。null なら次は必ず描く */
  #lastFill = null

  #renderVolume(value) {
    this.#el.volume.value = String(value)
    this.#setFill(this.#el.volume, value)
    this.#el.volumeValue.textContent = String(Math.round(value * 100))
  }

  #setFill(element, ratio) {
    element.style.setProperty('--fill', String(ratio))
  }

  #listen(target, type, handler, options) {
    target.addEventListener(type, handler, options)
    this.#disposers.push(() => target.removeEventListener(type, handler, options))
  }
}

/** 文字が変わるときだけ書き込む（同じ文字でも textContent に入れると組み直しが起きるため） */
function setText(element, text) {
  if (element.textContent !== text) element.textContent = text
}
