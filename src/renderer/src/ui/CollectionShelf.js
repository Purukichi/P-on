import { Emitter } from '../core/Emitter.js'
import { CollectionType, filterCollections } from '../core/Collections.js'
import { formatTime } from '../utils/time.js'
import { closestFrom, collect, create } from './dom.js'
import { artistLinks } from './ArtistLinks.js'
import { thumbnail, thumbnailNow } from './thumbs.js'
import { typeIcon } from './type-icons.js'
import { count } from '../utils/plural.js'
import {
  attachDragThumbnail,
  getCollectionDragData,
  getTrackDragData,
  isCollectionDrag,
  isTrackDrag,
  setCollectionDragData,
  setTrackDragData
} from './drag.js'

/** これ以上動かしたら矩形選択とみなす */
const MARQUEE_THRESHOLD = 6

/**
 * ホイール 1 回で流す距離の倍率。
 * 1 のままだと 1 段（およそカード 1 枚ぶん）が一瞬で飛んでしまうので、少し抑える。
 */
const WHEEL_STEP = 0.8

/**
 * 1 フレームで縮める距離の割合。
 * 0.16 だとおよそ 15 フレーム（60fps で 250ms ほど）かけて目標に着く。
 * 大きいほど機敏に、小さいほどゆったり滑る。
 */
const GLIDE_EASE = 0.16

/** deltaMode が「行」のとき、1 行を何 px とみなすか */
const WHEEL_LINE_HEIGHT = 40

/**
 * 画面下のコレクション棚。
 *
 * 表示はグリッドとリストの 2 通り。どちらも
 *   - チェックボックスで複数選択
 *   - 空きスペース、または Shift を押しながらのドラッグで矩形選択
 *   - 検索での絞り込み
 * ができる。
 *
 * カードの詳細（収録曲の一覧や操作）はすべて右クリックメニューに集約している。
 * ホバーで勝手に出るポップアップは、右クリックメニューとぶつかるので廃止した。
 *
 * events: 'play-collection' ({collectionId, trackId?}),
 *         'create-playlist', 'rename-playlist' (playlistId), 'delete-playlist' (playlistId),
 *         'add-track' ({playlistId, trackId}), 'album-cover' (albumName), 'rename-album' (albumName),
 *         'playlist-cover' (playlistId), 'playlist-cover-clear' (playlistId),
 *         'merge-collections' ({sourceId, targetId}), 'add-collection' ({playlistId, collectionId}),
 *         'edit-collection' (collectionId), 'delete-collection' (collectionId),
 *         'album-artist' (collectionId), 'track-artists' (collectionId),
 *         'group-selection' ({collectionIds, as: 'album'|'playlist'}),
 *         'delete-selection' (collectionIds),
 *         'drag-start', 'drag-end' (カードを掴んでいる間だけ受け皿を開くために使う),
 *         'queue-collection' (collectionId), 'queue-track' ({collectionId, trackId}),
 *         'types-change' (string[]) 並べる種類（プレイリスト / アルバム / シングル）が変わったとき
 */
export class CollectionShelf extends Emitter {
  #root
  #shelf
  #el
  /** 元データ（絞り込み前） @type {import('../core/Collections.js').Collection[]} */
  #all = []
  /** いま並べているもの @type {import('../core/Collections.js').Collection[]} */
  #visible = []
  #activeId = null
  #query = ''
  /**
   * いまの検索がアーティスト名のクリックで始まったものか。
   * その場合は、棚を畳んだ時点で検索も解除する（元の眺めに戻す）。
   */
  #artistQuery = false
  /** 棚に並べる種類（プレイリスト / アルバム / シングル）。前回の選び方を覚えておく */
  #types = loadTypes()
  /** @type {Set<string>} */
  #selected = new Set()
  #marquee = null
  /** 横送りの着地点。滑っている最中だけ入る */
  #glideTarget = null
  #glideFrame = null
  /** 直前に自分で置いた位置。ここから動いていたら、外から動かされたと判断する */
  #glideLast = 0

  constructor(root) {
    super()
    this.#root = root
  }

  get selectedIds() {
    return [...this.#selected]
  }

  clearSelection() {
    if (this.#selected.size === 0) return
    this.#selected.clear()
    this.#renderSelection()
  }

  mount() {
    this.#shelf = this.#root.querySelector('.shelf')
    this.#el = collect(this.#root, [
      'shelf-body',
      'shelf-list',
      'shelf-empty',
      'shelf-add',
      'shelf-menu',
      'shelf-search',
      'shelf-search-clear',
      'shelf-type-playlist',
      'shelf-type-album',
      'shelf-type-single',
      'shelf-view-grid',
      'shelf-view-list',
      'shelf-expand',
      'shelf-expand-label',
      'shelf-fold',
      'shelf-marquee',
      'shelf-selection',
      'shelf-selection-count',
      'shelf-make-album',
      'shelf-make-playlist',
      'shelf-delete-selection',
      'shelf-clear-selection'
    ])

    this.#bindToolbar()
    this.#bindCards()
    this.#bindContextMenu()
    this.#bindSelectionBar()
    this.#bindMarquee()
    this.#bindDropTargets()

    this.#el.shelfList.addEventListener('scroll', () => this.#closeMenu())
    this.#el.shelfBody.addEventListener('scroll', () => this.#closeMenu())

    /*
     * グリッドは（広げていないときは）縦に折り返さず、横へ並べ続ける。
     * ホイールは既定では縦にしか効かないので、回した分を横送りに振り替える。
     * 位置をその場で書き換えると一瞬で飛んで手応えが無いので、#glide が追いかける。
     */
    this.#el.shelfBody.addEventListener(
      'wheel',
      (event) => {
        if (this.#view !== 'grid') return
        // 「もっと見る」で広げたときは縦に折り返して並ぶので、ホイールは既定どおり縦に効かせる
        if (this.#shelf.dataset.expanded === 'true') return
        // Shift + ホイールは既定で横に流れるので、そのまま任せる
        if (event.shiftKey || event.deltaY === 0) return
        event.preventDefault()
        this.#glide(event.deltaY * (event.deltaMode === 1 ? WHEEL_LINE_HEIGHT : 1))
      },
      { passive: false }
    )

    // 高さが変わったら、その高さに収まる段数を取り直す
    /*
     * 高さが滑らかに変わっている間（リストの出し入れ・畳む）は段数を測り直さない。
     * 毎コマ測り直すと、そのたびにジャケットを全部並べ直してかくつくため。動き終わってから 1 度だけ合わせる
     */
    let sliding = 0
    this.#shelf.addEventListener('transitionrun', (event) => {
      if (event.target === this.#shelf && event.propertyName === 'height') sliding += 1
    })
    const settle = (event) => {
      if (event.target !== this.#shelf || event.propertyName !== 'height') return
      sliding = Math.max(0, sliding - 1)
      if (sliding === 0) this.#syncRows()
    }
    this.#shelf.addEventListener('transitionend', settle)
    this.#shelf.addEventListener('transitioncancel', settle)
    new ResizeObserver(() => {
      if (sliding === 0) this.#syncRows()
    }).observe(this.#el.shelfBody)

    return this
  }

  /**
   * ホイールで回したぶんを、滑らせながら横へ送る。
   *
   * 目標の位置だけを動かし、実際の位置は毎フレーム目標へ少しずつ近づける。
   * 回し続けているあいだは目標が伸び続けるので、そのまま流れが続く。
   *
   * @param {number} delta 送りたい距離（px）
   */
  #glide(delta) {
    const body = this.#el.shelfBody
    const limit = Math.max(0, body.scrollWidth - body.clientWidth)

    const from = this.#glideTarget ?? body.scrollLeft
    this.#glideTarget = Math.min(Math.max(from + delta * WHEEL_STEP, 0), limit)
    this.#glideLast = body.scrollLeft

    if (this.#glideFrame !== null) return

    const step = () => {
      /*
       * 自分が置いた位置から動いていたら、スクロールバーを掴まれた合図。
       * そのまま追いかけると、掴んだ先から元の位置へ引き戻してしまう。
       */
      if (Math.abs(body.scrollLeft - this.#glideLast) > 1) {
        this.#endGlide()
        return
      }

      const distance = this.#glideTarget - body.scrollLeft
      // 1px を切ったら着地させる（いつまでも小数を追いかけない）
      if (Math.abs(distance) < 1) {
        body.scrollLeft = this.#glideTarget
        this.#endGlide()
        return
      }

      /*
       * 端に着いて動かせなくなったら、そこで終わり。
       * scrollWidth から出した目標が実際に行ける位置をわずかに超えることがあり、
       * これが無いと届かない目標を永久に追いかけ続ける。
       */
      const before = body.scrollLeft
      body.scrollLeft += distance * GLIDE_EASE
      if (body.scrollLeft === before) {
        this.#endGlide()
        return
      }

      this.#glideLast = body.scrollLeft
      this.#glideFrame = requestAnimationFrame(step)
    }
    this.#glideFrame = requestAnimationFrame(step)
  }

  /** 横送りを終える。追いかけるのをやめて、目標も忘れる */
  #endGlide() {
    if (this.#glideFrame !== null) cancelAnimationFrame(this.#glideFrame)
    this.#glideFrame = null
    this.#glideTarget = null
    this.#glideLast = 0
  }

  /**
   * グリッドの段数。
   * 面の高さに収まるぶんだけ縦に積み、あふれた分は横へ流す。
   * 段数を決め打ちにすると、ウィンドウの高さによって余白が空いたり縦スクロールが出たりする。
   */
  #syncRows() {
    const body = this.#el.shelfBody
    const card = this.#el.shelfList.firstElementChild
    if (!card) return

    const styles = getComputedStyle(this.#el.shelfList)
    const gap = parseFloat(styles.rowGap) || 0
    const padding = parseFloat(styles.paddingTop) + parseFloat(styles.paddingBottom)
    const rowHeight = card.offsetHeight
    if (rowHeight <= 0) return

    const available = body.clientHeight - padding
    const rows = Math.max(1, Math.floor((available + gap) / (rowHeight + gap)))
    this.#el.shelfList.style.setProperty('--shelf-rows', String(rows))
  }

  /** @param {import('../core/Collections.js').Collection[]} collections */
  render(collections, { activeCollectionId = null } = {}) {
    this.#all = collections
    this.#activeId = activeCollectionId
    if (this.#peekEditing) {
      this.#pendingRender = true
      return
    }
    this.#renderList()
  }

  /**
   * 外から検索をかける（アーティスト名をクリックしたときなど）。
   * 検索欄に入れて走らせるだけなので、見えるものは手で打ったときと同じ。
   * 結果が数枚に絞られると畳んだ棚では窮屈なので、あわせて広げておく。
   */
  search(query, { expand = true, fromArtist = false } = {}) {
    this.#query = query
    this.#artistQuery = fromArtist
    this.#el.shelfSearch.value = query
    if (expand) {
      if (this.#folded) this.#setFolded(false)
      this.#setExpanded(true)
    }
    this.#renderList()
    this.#el.shelfBody.scrollLeft = 0
    this.#el.shelfBody.scrollTop = 0
    return this.#visible.length
  }

  /** 検索を解除して、全部が並んだ状態に戻す */
  clearSearch() {
    if (this.#query === '') return
    this.#query = ''
    this.#artistQuery = false
    this.#el.shelfSearch.value = ''
    this.#renderList()
  }

  // ---- ツールバー ----------------------------------------------------------

  #bindToolbar() {
    this.#el.shelfAdd.addEventListener('click', () => this.emit('create-playlist'))

    this.#el.shelfSearch.addEventListener('input', () => {
      this.#query = this.#el.shelfSearch.value
      // 手で打ち直した時点で、アーティスト名から来た検索ではなくなる
      this.#artistQuery = false
      this.#renderList()
    })

    this.#el.shelfSearchClear.addEventListener('click', () => {
      this.clearSearch()
      this.#el.shelfSearch.focus()
    })

    for (const [type, button] of this.#typeButtons()) {
      button.append(typeIcon(type))
      button.addEventListener('click', () => this.#toggleType(type))
    }
    this.#syncTypeButtons()

    this.#el.shelfViewGrid.addEventListener('click', () => this.#setView('grid'))
    this.#el.shelfViewList.addEventListener('click', () => this.#setView('list'))

    // ボタンに触れた時点で、広げたときに見えるジャケットを先に用意し始める
    this.#el.shelfExpand.addEventListener('pointerenter', () => this.#prepareCards())

    this.#el.shelfExpand.addEventListener('click', () => {
      // 畳んであるときは、戻すのと同時に広げる（高さの動きはまとめて CSS に任せる）
      if (this.#folded) {
        this.#setFolded(false)
        this.#setExpanded(true)
        return
      }
      this.#toggleExpanded(this.#shelf.dataset.expanded !== 'true')
    })

    this.#el.shelfFold.addEventListener('click', () => {
      const folding = !this.#folded
      if (folding && this.#shelf.dataset.expanded === 'true') this.#setExpanded(false)
      this.#setFolded(folding)
    })
    this.#setFolded(loadFolded(), { animate: false })
  }

  // ---- 畳む -----------------------------------------------------------------

  get #folded() {
    return this.#shelf.dataset.folded === 'true'
  }

  /** 動きが終わったら外す印。この間だけ高さとリストの下の空きを滑らかに変える */
  #foldTimer = null

  /**
   * ライブラリを上のロゴのカードと同じ高さまで畳む / 戻す。
   * 空いた分は曲のリストが下へ伸びて使う。前回の状態は覚えておく。
   */
  #setFolded(folded, { animate = true } = {}) {
    this.#shelf.dataset.folded = String(folded)
    this.#root.dataset.shelfFolded = String(folded)
    const label = folded ? 'Restore library' : 'Minimize library'
    this.#el.shelfFold.dataset.tip = label
    this.#el.shelfFold.setAttribute('aria-label', label)
    this.#el.shelfFold.setAttribute('aria-pressed', String(folded))
    this.#closeMenu()
    saveFolded(folded)

    clearTimeout(this.#foldTimer)
    if (!animate) {
      delete this.#root.dataset.shelfFolding
      return
    }
    this.#root.dataset.shelfFolding = ''
    // transition の 420ms より少し長く待ってから外す
    this.#foldTimer = setTimeout(() => {
      delete this.#root.dataset.shelfFolding
      this.#syncRows()
    }, 480)
  }

  /** 開け閉めの動き（Web Animations）。動いている間は押し直しを受けない */
  #expandAnimation = null
  /** 広げる前の用意（ジャケットの読み込み）をしている最中か */
  #preparing = false

  /**
   * 広げたときに見えるジャケットを、動かす前に読み込んで絵に戻しておく（デコード）。
   * 動いている最中に読み込みが重なると、その分だけコマが落ちるので、
   * 先に用意して、そろってから（長くても PREPARE_LIMIT ms 待って）動かす。
   */
  #prepareCards() {
    const cards = [...this.#el.shelfList.children].slice(0, PREPARE_CARDS)
    const jobs = cards.map(async (card) => {
      const image = card.querySelector('.card__image')
      if (!image) return
      const collection = this.#find(card.dataset.collectionId)
      const url = collection?.coverUrl
      if (url) {
        const src = await thumbnail(url, { urgent: true })
        if (image.getAttribute('src') !== src) image.src = src
      }
      if (image.getAttribute('src')) await image.decode().catch(() => {})
    })
    return Promise.race([Promise.all(jobs), new Promise((resolve) => setTimeout(resolve, PREPARE_LIMIT))])
  }

  /*
   * 「もっと見る」の開け閉めを動かす。
   * 高さを少しずつ変えると、そのたびに中のジャケットを全部並べ直すので、ライブラリが大きいとかくつく。
   * そこで高さと並びは一度で切り替え、見た目だけを動かす（transform・clip-path・opacity は並べ直しが要らない）。
   *
   * - 棚: 下へずらして下端を切った所から元へ戻す。面の濃さも同じ動きの中で変える
   * - ジャケット: 切り替える前の位置から、切り替えた後の位置へ動かす（見えているものだけ。大きさは変えない）
   *
   * 閉じるときは広げたままの形で動かし、終わったところで並びを切り替える。
   */
  #toggleExpanded(expanded) {
    const shelf = this.#shelf
    const animate =
      document.documentElement.dataset.platform !== 'mobile' &&
      !matchMedia('(prefers-reduced-motion: reduce)').matches &&
      typeof shelf.animate === 'function'
    if (this.#expandAnimation || this.#preparing) return
    if (!animate) {
      this.#setExpanded(expanded)
      return
    }
    // 広げるときは、見えるようになるジャケットを先に用意してから動かす
    if (expanded) {
      this.#preparing = true
      this.#prepareCards().then(() => {
        this.#preparing = false
        this.#runExpand(expanded)
      })
      return
    }
    this.#runExpand(expanded)
  }

  #runExpand(expanded) {
    const shelf = this.#shelf

    // 高さと面の色の transition を切って、切り替えの前後を測る
    shelf.style.transition = 'none'
    // 濃い面の層の transition も止める（Web Animations で動かすので、二重に動かないように）
    shelf.dataset.animating = 'true'
    const from = this.#measureShelf()
    this.#setExpanded(expanded)
    // 段数は高さの変化を見て後から入るので、測る前にここで合わせておく
    this.#syncRows()
    const to = this.#measureShelf()
    const shift = Math.abs(to.rect.height - from.rect.height)

    const radius = getComputedStyle(shelf).borderTopLeftRadius
    const timing = { duration: 420, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' }
    const animations = []
    // 広げるときと、高さの変わらない切り替えは、切り替えた後の並びから前の見た目へ戻すように動かす
    const forward = !expanded && shift >= 1

    if (forward) {
      // 閉じるときは、広げたままの形で下げてから畳む
      this.#setExpanded(true)
      const lowered = { transform: `translateY(${shift}px)`, clipPath: `inset(0 0 ${shift}px 0 round ${radius})` }
      const raised = { transform: 'translateY(0)', clipPath: `inset(0 0 0 0 round ${radius})` }
      animations.push(
        shelf.animate(
          [
            raised,
            lowered
          ],
          { ...timing, fill: 'forwards' }
        )
      )
      // ジャケットは、広げた並びの位置から畳んだ並びの位置へ
      for (const [card, start] of from.cards) {
        const end = to.cards.get(card)
        if (end) {
          animations.push(
            card.animate([{ transform: 'none' }, { transform: cardOffset(end, start) }], {
              ...timing,
              fill: 'forwards'
            })
          )
        } else {
          animations.push(card.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 200, fill: 'forwards' }))
        }
      }
    } else {
      const frames =
        shift >= 1
          ? [
              { transform: `translateY(${shift}px)`, clipPath: `inset(0 0 ${shift}px 0 round ${radius})` },
              { transform: 'translateY(0)', clipPath: `inset(0 0 0 0 round ${radius})` }
            ]
          : [{}, {}]
      animations.push(shelf.animate(frames, timing))
      // ジャケットは、切り替える前の位置から今の位置へ。前は見えていなかったものは浮かび上がらせる
      for (const [card, end] of to.cards) {
        const start = from.cards.get(card)
        animations.push(
          start
            ? card.animate([{ transform: cardOffset(start, end) }, { transform: 'none' }], timing)
            : card.animate([{ opacity: 0 }, { opacity: 1 }], {
                duration: 280,
                delay: 140,
                easing: 'ease-out',
                fill: 'backwards'
              })
        )
      }
    }

    /*
     * 面の濃さ。色そのものを動かすと、毎コマ棚の面（ノイズの模様ごと）を塗り直すことになるので、
     * 濃い面を重ねた層（::before）の透明度だけを動かす（塗り直しが要らない）
     */
    if (from.veil !== to.veil) {
      animations.push(
        shelf.animate([{ opacity: from.veil }, { opacity: to.veil }], {
          ...timing,
          pseudoElement: '::before',
          fill: forward ? 'forwards' : 'none'
        })
      )
    }

    this.#expandAnimation = animations[0]
    Promise.all(animations.map((animation) => animation.finished.catch(() => {}))).then(() => {
      if (forward) {
        this.#setExpanded(false)
        this.#syncRows()
      }
      for (const animation of animations) animation.cancel()
      // 切り替えた高さと色を先に確定させてから transition を戻す（戻したあとに滑らないように）
      shelf.getBoundingClientRect()
      getComputedStyle(shelf, '::before').opacity
      shelf.style.transition = ''
      delete shelf.dataset.animating
      this.#expandAnimation = null
    })
  }

  /**
   * 棚の位置・面の色と、いま見えているジャケットの位置（棚の左上から測る）を取る。
   * @returns {{rect: DOMRect, veil: number, cards: Map<Element, {x: number, y: number}>}}
   */
  #measureShelf() {
    const rect = this.#shelf.getBoundingClientRect()
    const body = this.#el.shelfBody.getBoundingClientRect()
    const cards = new Map()
    for (const card of this.#el.shelfList.children) {
      const r = card.getBoundingClientRect()
      // 真ん中が並びの窓の中にあるものだけを「見えている」とする（端で見切れているものは動かさず、薄く出し入れする）
      const cx = r.left + r.width / 2
      const cy = r.top + r.height / 2
      if (r.width === 0 || cx < body.left || cx > body.right || cy < body.top || cy > body.bottom) continue
      cards.set(card, { x: r.left - rect.left, y: r.top - rect.top })
    }
    return { rect, veil: Number(getComputedStyle(this.#shelf, '::before').opacity), cards }
  }

  #setExpanded(expanded) {
    this.#shelf.dataset.expanded = String(expanded)
    // 展開中はメインUIをコンパクトな 1 行に切り替える（CSS 側が拾う）
    this.#root.dataset.shelfExpanded = String(expanded)
    this.#el.shelfExpandLabel.textContent = expanded ? 'Show less' : 'Show more'
    this.#el.shelfExpand.setAttribute('aria-label', expanded ? 'Show less' : 'Show more')
    this.#closeMenu()

    /*
     * アーティスト名から開いた検索は、畳んだ時点で解除する。
     * 「広げて絞り込んだ状態」を見せるための一時的な表示なので、
     * 畳んだあとも絞り込みが residual に残っていると、曲が消えたように見えてしまう。
     */
    if (!expanded && this.#artistQuery) this.clearSearch()
  }

  /** 種類ごとの絞り込みボタン */
  #typeButtons() {
    return [
      [CollectionType.PLAYLIST, this.#el.shelfTypePlaylist],
      [CollectionType.ALBUM, this.#el.shelfTypeAlbum],
      [CollectionType.SINGLE, this.#el.shelfTypeSingle]
    ]
  }

  /** その種類を並べる / 並べないを切り替える。全部を外すこともできる（棚は空の案内になる） */
  #toggleType(type) {
    if (this.#types.has(type)) this.#types.delete(type)
    else this.#types.add(type)
    saveTypes(this.#types)
    this.#syncTypeButtons()
    this.#closeMenu()
    this.#renderList()
    this.emit('types-change', [...this.#types])
  }

  #syncTypeButtons() {
    for (const [type, button] of this.#typeButtons()) {
      const on = this.#types.has(type)
      const label = TYPE_LABELS[type]
      button.dataset.active = String(on)
      button.setAttribute('aria-pressed', String(on))
      button.setAttribute('aria-label', `Show ${label}`)
      button.dataset.tip = on ? `Showing ${label} (click to hide)` : `Hiding ${label} (click to show)`
    }
  }

  #setView(view) {
    this.#shelf.dataset.view = view
    this.#el.shelfViewGrid.dataset.active = String(view === 'grid')
    this.#el.shelfViewList.dataset.active = String(view === 'list')
    this.#closeMenu()
    this.#renderList()
  }

  get #view() {
    return this.#shelf.dataset.view === 'list' ? 'list' : 'grid'
  }

  // ---- 一覧の描画 ----------------------------------------------------------

  #renderList() {
    const shown = this.#all.filter((collection) => this.#types.has(collection.type))
    this.#visible = filterCollections(shown, this.#query)

    this.#el.shelfList.replaceChildren(
      ...this.#visible.map((collection, index) => this.#renderCard(collection, index))
    )

    this.#el.shelfSearchClear.hidden = this.#query.length === 0
    // 段数はカードの実寸から測るので、並べ終えてから取り直す
    this.#syncRows()

    const nothing = this.#visible.length === 0
    this.#el.shelfEmpty.hidden = !nothing
    this.#el.shelfEmpty.textContent =
      this.#all.length === 0
        ? 'Drag audio files into the window to import them'
        : this.#types.size === 0
          ? 'No types selected (use the buttons next to the search box to show playlists, albums or singles)'
          : shown.length === 0
            ? 'Nothing of the selected types yet'
            : 'No results'

    // 消えたカードの選択は落とす
    for (const id of [...this.#selected]) {
      if (!this.#all.some((c) => c.id === id)) this.#selected.delete(id)
    }
    this.#renderSelection()
    this.#closeMenu()
  }

  /**
   * 縮小版がまだ無いとき、元の画像をそのまま読ませるカードの数。
   * 起動してすぐ見える所（畳んだ 1 段）だけは待たせずに出し、残りは縮小版ができてから絵を入れる
   * （元の大きな画像を何十枚も読ませると、広げたときにかくつくため）
   */
  static #EAGER = 6

  #renderCard(collection, index = 0) {
    const isActive = collection.id === this.#activeId

    const card = create('div', {
      className: 'card',
      attrs: {
        'data-collection-id': collection.id,
        'data-type': collection.type,
        'data-active': String(isActive),
        'data-selected': String(this.#selected.has(collection.id)),
        draggable: 'true',
        role: 'button',
        tabindex: '0'
      }
    })

    const art = create('span', {
      className: 'card__art',
      attrs: { 'data-empty': String(!collection.coverUrl) }
    })
    if (collection.coverUrl) {
      const url = collection.coverUrl
      const small = thumbnailNow(url)
      const eager = index < CollectionShelf.#EAGER
      const image = create('img', {
        className: 'card__image',
        attrs: { src: small ?? (eager ? url : null), alt: '', decoding: 'async' }
      })
      if (!small) {
        // 縮小版ができたら差し替える（前のほうのカードから順に作る）
        thumbnail(url, { urgent: eager }).then((src) => {
          if (image.getAttribute('src') !== src) image.src = src
        })
      }
      art.append(image)
    }
    art.append(create('span', { className: 'card__badge', children: [typeIcon(collection.type)] }))
    art.append(this.#renderPeek(collection))

    // 選択用のチェックボックス。押し間違えたときはもう一度押せば外れる
    const check = create('span', {
      className: 'card__check',
      attrs: { 'data-action': 'select', role: 'checkbox', tabindex: '0' }
    })
    check.setAttribute('aria-checked', String(this.#selected.has(collection.id)))
    check.append(checkIcon())

    card.append(
      art,
      check,
      create('span', { className: 'card__name', text: collection.name }),
      create('span', { className: 'card__sub', text: collection.subtitle })
    )

    if (this.#view === 'list') {
      card.append(
        create('span', {
          className: 'card__meta',
          text: `${typeLabel(collection.type)} · ${count(collection.size, 'track')}`
        })
      )
    }

    return card
  }

  /**
   * ジャケットにポインタを乗せたときだけ下から出る、名前とアーティストの札。
   * デスクトップでは、ジャケットの下の名前の行を出さず、名前はこの札だけで見せる（2 行まで）。
   * アーティスト名は押すとその人で棚を検索する（札が出ている間だけ押せる）。鉛筆を押すとその場で書き換えられる。
   */
  #renderPeek(collection) {
    const edit = create('button', {
      className: 'card__peek-edit',
      attrs: {
        type: 'button',
        'data-action': 'peek-edit',
        'data-tip': collection.type === CollectionType.PLAYLIST ? 'Rename' : 'Edit name and artist',
        'aria-label': collection.type === CollectionType.PLAYLIST ? 'Rename' : 'Edit name and artist',
        tabindex: '-1'
      },
      children: [pencilIcon()]
    })
    return create('span', {
      className: 'card__peek',
      children: [
        create('span', {
          className: 'card__peek-text',
          children: [
            create('span', { className: 'card__peek-name', text: collection.name }),
            create('span', { className: 'card__peek-sub', children: peekSub(collection) })
          ]
        }),
        edit
      ]
    })
  }

  // ---- 札からの書き換え ------------------------------------------------------

  /** 書き換え中のカード。その間は棚を描き直さない（入力中の欄が消えないように） */
  #peekEditing = null
  /** 書き換え中に届いた描き直し */
  #pendingRender = false

  /** 札の名前とアーティストを入力欄に変える。プレイリストは名前だけ（下の行は曲数なので） */
  #startPeekEdit(card) {
    const collection = this.#find(card.dataset.collectionId)
    if (!collection || this.#peekEditing) return
    const peek = card.querySelector('.card__peek')
    const text = peek.querySelector('.card__peek-text')

    const nameInput = create('input', {
      className: 'card__peek-input card__peek-input--name',
      attrs: { type: 'text', 'aria-label': collection.type === CollectionType.SINGLE ? 'Title' : 'Name', spellcheck: 'false' }
    })
    nameInput.value = collection.type === CollectionType.SINGLE ? collection.tracks[0]?.title ?? '' : collection.name
    const inputs = [nameInput]

    let subInput = null
    if (collection.type !== CollectionType.PLAYLIST) {
      subInput = create('input', {
        className: 'card__peek-input card__peek-input--sub',
        attrs: {
          type: 'text',
          'aria-label': collection.type === CollectionType.ALBUM ? 'Album artist' : 'Artist',
          placeholder: collection.type === CollectionType.ALBUM ? 'Album artist' : 'Artist',
          spellcheck: 'false'
        }
      })
      subInput.value =
        collection.type === CollectionType.ALBUM
          ? collection.ownArtist ?? collection.trackArtists.join(', ')
          : collection.tracks[0]?.artist ?? ''
      inputs.push(subInput)
    }

    const before = inputs.map((input) => input.value)
    text.replaceChildren(...inputs)
    card.dataset.editing = 'true'
    // 掴める要素の中だと、入力欄の文字をなぞって選べないので、書き換えの間は掴めなくする
    card.draggable = false
    this.#peekEditing = card
    nameInput.focus()
    nameInput.select()

    const finish = (save) => {
      if (this.#peekEditing !== card) return
      this.#peekEditing = null
      const after = inputs.map((input) => input.value.trim())
      const changed = after.some((value, i) => value !== before[i].trim())
      if (save && changed) {
        this.emit('edit-names', {
          collectionId: collection.id,
          name: after[0],
          sub: subInput ? after[1] : null
        })
      }
      // 描き直しで元の札に戻す（保存したときは、新しい名前で描き直される）
      this.#pendingRender = false
      this.#renderList()
    }

    for (const input of inputs) {
      input.addEventListener('keydown', (event) => {
        event.stopPropagation()
        if (event.key === 'Enter') {
          event.preventDefault()
          finish(true)
        } else if (event.key === 'Escape') {
          event.preventDefault()
          finish(false)
        }
      })
    }
    // 札の外へフォーカスが出たら、そのまま保存する（表の書き換えと同じ）
    peek.addEventListener('focusout', (event) => {
      if (event.relatedTarget && peek.contains(event.relatedTarget)) return
      finish(true)
    })
  }

  // ---- カードの操作 --------------------------------------------------------

  #bindCards() {
    const list = this.#el.shelfList

    list.addEventListener('click', (event) => {
      const card = event.target.closest('[data-collection-id]')
      if (!card) return
      const collection = this.#find(card.dataset.collectionId)
      if (!collection) return

      // 札のアーティスト名は検索（main.js の bindArtistLinks が拾う）。再生はしない
      if (event.target.closest('[data-artist]')) return

      // 札の鉛筆は書き換え、書き換え中の札の中は何もしない（再生しない）
      if (event.target.closest('[data-action="peek-edit"]')) {
        event.preventDefault()
        if (card.dataset.editing === 'true') return
        this.#startPeekEdit(card)
        return
      }
      if (card.dataset.editing === 'true') return

      // チェックボックス、または修飾キー付きクリックは選択の切り替え
      if (event.target.closest('[data-action="select"]') || event.ctrlKey || event.metaKey || event.shiftKey) {
        event.preventDefault()
        this.#toggleSelection(collection.id)
        return
      }

      /*
       * 再生しても選択は解除しない。
       * 解除するのは「選択を解除」ボタンか、選択を使う操作が終わったときだけ。
       * （途中で外れると、選び直しからやり直すことになって煩わしい）
       */
      this.emit('play-collection', { collectionId: collection.id })
    })

    list.addEventListener('keydown', (event) => {
      const card = event.target.closest('[data-collection-id]')
      if (!card) return
      if (event.target.closest('input')) return
      if (event.key !== 'Enter' && event.key !== ' ') return
      event.preventDefault()
      if (event.target.closest('[data-action="select"]')) this.#toggleSelection(card.dataset.collectionId)
      else this.emit('play-collection', { collectionId: card.dataset.collectionId })
    })

  }

  // ---- 矩形選択 ------------------------------------------------------------

  /** 空きスペースを押してドラッグすると、触れたカードを選択する */
  #bindMarquee() {
    const body = this.#el.shelfBody
    const box = this.#el.shelfMarquee

    body.addEventListener('pointerdown', (event) => {
      if (event.button !== 0) return

      /*
       * 矩形選択は Shift を押している間だけ。
       * 何も押していないドラッグはカードの並べ替え / ゴミ箱行きに使うので、
       * 意図をはっきり分けている。
       */
      if (!event.shiftKey) return
      event.preventDefault()

      const rect = body.getBoundingClientRect()
      this.#marquee = {
        startX: event.clientX - rect.left + body.scrollLeft,
        startY: event.clientY - rect.top + body.scrollTop,
        active: false
      }
      // 実ポインタが無い（合成イベント等）場合は捕捉できないので握りつぶす
      try {
        body.setPointerCapture(event.pointerId)
      } catch {
        /* 捕捉できなくても矩形選択自体は動く */
      }
    })

    body.addEventListener('pointermove', (event) => {
      if (!this.#marquee) return
      const rect = body.getBoundingClientRect()
      const x = event.clientX - rect.left + body.scrollLeft
      const y = event.clientY - rect.top + body.scrollTop
      const { startX, startY } = this.#marquee

      if (!this.#marquee.active) {
        if (Math.abs(x - startX) < MARQUEE_THRESHOLD && Math.abs(y - startY) < MARQUEE_THRESHOLD) return
        this.#marquee.active = true
        // すでに選んでいるものは残したまま、なぞったぶんを足していく
        box.hidden = false
        this.#closeMenu()
      }

      const left = Math.min(x, startX)
      const top = Math.min(y, startY)
      const width = Math.abs(x - startX)
      const height = Math.abs(y - startY)
      Object.assign(box.style, {
        left: `${left}px`,
        top: `${top}px`,
        width: `${width}px`,
        height: `${height}px`
      })

      this.#selectWithin({ left, top, right: left + width, bottom: top + height })
    })

    const finish = (event) => {
      if (!this.#marquee) return
      if (body.hasPointerCapture?.(event.pointerId)) body.releasePointerCapture(event.pointerId)
      box.hidden = true
      this.#marquee = null
    }
    body.addEventListener('pointerup', finish)
    body.addEventListener('pointercancel', finish)
  }

  /** 矩形に重なっているカードを選択状態にする */
  #selectWithin(area) {
    const body = this.#el.shelfBody
    const bodyRect = body.getBoundingClientRect()

    for (const card of this.#el.shelfList.children) {
      const rect = card.getBoundingClientRect()
      const left = rect.left - bodyRect.left + body.scrollLeft
      const top = rect.top - bodyRect.top + body.scrollTop
      const hit =
        left < area.right && left + rect.width > area.left && top < area.bottom && top + rect.height > area.top
      if (hit) this.#selected.add(card.dataset.collectionId)
    }
    this.#renderSelection()
  }

  // ---- ドラッグ&ドロップ ----------------------------------------------------

  #bindDropTargets() {
    const list = this.#el.shelfList

    list.addEventListener('dragstart', (event) => {
      const card = event.target.closest('[data-collection-id]')
      if (!card) return
      const collection = this.#find(card.dataset.collectionId)
      if (!collection) return

      /*
       * 選択済みのカードを掴んだときは、選択しているものをまとめて運ぶ。
       * そのままゴミ箱へ落とせば一括削除になる。
       */
      const ids = this.#selected.has(collection.id) && this.#selected.size > 1
        ? this.selectedIds
        : [collection.id]

      setCollectionDragData(event, ids)
      attachDragThumbnail(event, {
        coverUrl: collection.coverUrl,
        label: ids.length > 1 ? count(ids.length, 'item') : collection.name
      })
      for (const id of ids) {
        this.#cardOf(id)?.setAttribute('data-dragging', 'true')
      }
      this.#closeMenu()
      // 掴んでいる間だけ、右の一覧を受け皿として開いてもらう
      this.emit('drag-start')
    })

    list.addEventListener('dragend', () => {
      for (const card of this.#el.shelfList.children) card.dataset.dragging = 'false'
      this.emit('drag-end')
    })

    list.addEventListener('dragover', (event) => {
      const card = this.#dropTargetFor(event)
      if (!card) return
      event.preventDefault()
      event.dataTransfer.dropEffect = 'copy'
      card.dataset.dropping = 'true'
    })

    list.addEventListener('dragleave', (event) => {
      const card = event.target.closest('[data-collection-id]')
      if (card) card.dataset.dropping = 'false'
    })

    list.addEventListener('drop', (event) => {
      const card = this.#dropTargetFor(event)
      if (!card) return
      event.preventDefault()
      card.dataset.dropping = 'false'

      const target = this.#find(card.dataset.collectionId)
      if (!target) return

      if (isTrackDrag(event)) {
        const trackId = getTrackDragData(event)
        if (trackId) this.emit('add-track', { playlistId: target.sourceId, trackId })
        return
      }

      const sources = getCollectionDragData(event).filter((id) => id !== target.id)
      if (sources.length === 0) return

      if (target.type === CollectionType.PLAYLIST) {
        for (const collectionId of sources) {
          this.emit('add-collection', { playlistId: target.sourceId, collectionId })
        }
      } else {
        this.emit('merge-collections', { sourceIds: sources, targetId: target.id })
      }
    })
  }

  #cardOf(collectionId) {
    return this.#el.shelfList.querySelector(`[data-collection-id="${CSS.escape(collectionId)}"]`)
  }

  #dropTargetFor(event) {
    const card = event.target.closest('[data-collection-id]')
    if (!card || card.dataset.dragging === 'true') return null
    if (isTrackDrag(event)) return card.dataset.type === 'playlist' ? card : null
    if (isCollectionDrag(event)) return card
    return null
  }

  // ---- 右クリックメニュー ---------------------------------------------------

  #bindContextMenu() {
    const menu = this.#el.shelfMenu

    this.#el.shelfList.addEventListener('contextmenu', (event) => {
      const card = event.target.closest('[data-collection-id]')
      if (!card) return
      event.preventDefault()
      const collection = this.#find(card.dataset.collectionId)
      if (collection) this.#openMenu(collection, event.clientX, event.clientY)
    })

    menu.addEventListener('click', (event) => {
      const collectionId = menu.dataset.collectionId

      // 収録曲の行。「＋」を押したときはキューへ、それ以外はその曲から再生する
      const row = event.target.closest('[data-track-id]')
      if (row) {
        const rowAction = event.target.closest('[data-menu-action]')?.dataset.menuAction
        this.#closeMenu()
        if (rowAction === 'queue-track') {
          this.emit('queue-track', { collectionId, trackId: row.dataset.trackId })
        } else {
          this.emit('play-collection', { collectionId, trackId: row.dataset.trackId })
        }
        return
      }

      const item = event.target.closest('[data-menu-action]')
      if (!item) return
      const collection = this.#find(collectionId)
      this.#closeMenu()
      if (!collection) return

      switch (item.dataset.menuAction) {
        case 'play':
          this.emit('play-collection', { collectionId })
          break
        case 'queue':
          this.emit('queue-collection', collectionId)
          break
        case 'edit':
          this.emit('edit-collection', collectionId)
          break
        case 'album-cover':
          this.emit('album-cover', collection.name)
          break
        case 'rename-album':
          this.emit('rename-album', collection.name)
          break
        case 'album-artist':
          this.emit('album-artist', collection.id)
          break
        case 'track-artists':
          this.emit('track-artists', collection.id)
          break
        case 'rename-playlist':
          this.emit('rename-playlist', collection.sourceId)
          break
        case 'playlist-cover':
          this.emit('playlist-cover', collection.sourceId)
          break
        case 'playlist-cover-clear':
          this.emit('playlist-cover-clear', collection.sourceId)
          break
        case 'delete':
          this.emit('delete-collection', collectionId)
          break
      }
    })

    /*
     * メニューの収録曲を掴んで運ぶ。
     * 落とし先は右の一覧（再生キューに足す）と、棚のプレイリストのカード。
     * 掴んでいる間だけ受け皿を開いてもらうため、カードのときと同じ合図を出す。
     */
    menu.addEventListener('dragstart', (event) => {
      const row = event.target.closest('[data-track-id]')
      if (!row) return

      const collection = this.#find(menu.dataset.collectionId)
      const track = collection?.tracks.find((t) => t.id === row.dataset.trackId)
      setTrackDragData(event, row.dataset.trackId)
      if (track) attachDragThumbnail(event, { coverUrl: track.coverUrl, label: track.displayTitle })
      this.emit('drag-start')
    })

    /*
     * 運び終えたらメニューは畳む。
     * 掴んだ時点で消すと、ドラッグそのものが途中で切れてしまう。
     */
    menu.addEventListener('dragend', () => {
      this.emit('drag-end')
      this.#closeMenu()
    })

    window.addEventListener('pointerdown', (event) => {
      if (!closestFrom(event.target, '[data-el="shelf-menu"]')) this.#closeMenu()
    })
    window.addEventListener('keydown', (event) => {
      if (event.key === 'Escape') this.#closeMenu()
    })
  }

  #openMenu(collection, x, y) {
    const menu = this.#el.shelfMenu
    menu.dataset.collectionId = collection.id
    menu.replaceChildren(...this.#menuItemsFor(collection))
    menu.hidden = false

    const rect = menu.getBoundingClientRect()
    menu.style.left = `${Math.min(x, window.innerWidth - rect.width - 8)}px`
    menu.style.top = `${Math.max(8, Math.min(y, window.innerHeight - rect.height - 8) - rect.height / 2)}px`
  }

  /**
   * メニューの中身。
   * 以前はホバーのポップアップに出していた収録曲の一覧も、ここにまとめてある。
   */
  #menuItemsFor(collection) {
    const item = (action, text, variant) =>
      create('button', {
        className: variant ? `menu__item menu__item--${variant}` : 'menu__item',
        text,
        attrs: { type: 'button', 'data-menu-action': action }
      })

    const parts = [
      create('div', {
        className: 'menu__head',
        children: [
          create('span', { className: 'menu__type', text: typeLabel(collection.type) }),
          create('span', { className: 'menu__name', text: collection.name }),
          create('span', { className: 'menu__sub', text: collection.subtitle })
        ]
      }),
      item('play', 'Play from the start'),
      // 棚から右のリストへドラッグするのと同じこと。メニューからでも足せるようにしておく
      item('queue', 'Add to queue')
    ]

    if (collection.type === CollectionType.PLAYLIST) {
      parts.push(item('playlist-cover', 'Change playlist artwork'))
      // 自前のジャケットを持っているときだけ「外す」を出す（収録曲のものに戻る）
      if (collection.ownCoverUrl) parts.push(item('playlist-cover-clear', 'Remove artwork'))
      parts.push(item('rename-playlist', 'Rename'), item('delete', 'Delete playlist', 'danger'))
    } else if (collection.type === CollectionType.ALBUM) {
      /*
       * アーティストは 2 段構え。
       * 上はアルバムとしての表記（V.A. など）で、収録曲には触らない。
       * 下は収録曲そのものの書き換えなので、まとめて直したいときだけ使う。
       */
      parts.push(
        item('album-cover', 'Change album artwork'),
        item('rename-album', 'Rename album'),
        item('album-artist', 'Change album artist'),
        item('track-artists', 'Change all track artists'),
        item('delete', 'Delete album', 'danger')
      )
    } else {
      parts.push(item('edit', 'Edit track info'), item('delete', 'Delete track', 'danger'))
    }

    // 収録曲。1 曲だけのシングルでは省く
    if (collection.tracks.length > 1) {
      const list = create('ol', { className: 'menu__tracks' })
      collection.tracks.forEach((track, index) => {
        list.append(
          create('li', {
            className: 'menu__track',
            // 掴んで右の一覧（再生キュー）やプレイリストのカードへ運べる
            attrs: { 'data-track-id': track.id, draggable: 'true', role: 'button', tabindex: '0' },
            children: [
              create('span', { className: 'menu__index', text: String(index + 1).padStart(2, '0') }),
              create('span', { className: 'menu__title', text: track.displayTitle }),
              create('span', {
                className: 'menu__time',
                text: Number.isFinite(track.duration) ? formatTime(track.duration) : '--:--'
              }),
              // この曲だけを再生キューへ。行そのものを押したときは今までどおり再生
              create('button', {
                className: 'menu__queue',
                text: '＋',
                attrs: {
                  type: 'button',
                  'data-menu-action': 'queue-track',
                  'data-tip': 'Add this track to the queue'
                }
              })
            ]
          })
        )
      })
      parts.push(create('div', { className: 'menu__divider' }), list)
    }

    return parts
  }

  #closeMenu() {
    this.#el.shelfMenu.hidden = true
  }

  // ---- 選択 ----------------------------------------------------------------

  #bindSelectionBar() {
    this.#el.shelfMakeAlbum.addEventListener('click', () => {
      this.emit('group-selection', { collectionIds: this.selectedIds, as: 'album' })
    })
    this.#el.shelfMakePlaylist.addEventListener('click', () => {
      this.emit('group-selection', { collectionIds: this.selectedIds, as: 'playlist' })
    })
    /*
     * ゴミ箱までドラッグしなくても消せるようにしておく。
     * 棚を広げているとゴミ箱が遠く、掴んだまま運ぶのが億劫なため。
     */
    this.#el.shelfDeleteSelection.addEventListener('click', () => {
      this.emit('delete-selection', this.selectedIds)
    })
    this.#el.shelfClearSelection.addEventListener('click', () => this.clearSelection())
  }

  #toggleSelection(collectionId) {
    if (this.#selected.has(collectionId)) this.#selected.delete(collectionId)
    else this.#selected.add(collectionId)
    this.#renderSelection()
  }

  #renderSelection() {
    for (const card of this.#el.shelfList.children) {
      const on = this.#selected.has(card.dataset.collectionId)
      card.dataset.selected = String(on)
      card.querySelector('.card__check')?.setAttribute('aria-checked', String(on))
    }
    this.#el.shelfSelection.hidden = this.#selected.size === 0
    this.#el.shelfSelectionCount.textContent = `${this.#selected.size} selected`
    this.#el.shelfMakeAlbum.disabled = this.#selected.size === 0
    this.#el.shelfMakePlaylist.disabled = this.#selected.size === 0
    this.#el.shelfDeleteSelection.disabled = this.#selected.size === 0
  }

  #find(collectionId) {
    return this.#all.find((collection) => collection.id === collectionId) ?? null
  }
}

function typeLabel(type) {
  if (type === CollectionType.PLAYLIST) return 'PLAYLIST'
  if (type === CollectionType.ALBUM) return 'ALBUM'
  return 'SINGLE'
}

function checkIcon() {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
  svg.setAttribute('viewBox', '0 0 24 24')
  svg.setAttribute('aria-hidden', 'true')
  svg.append(pathEl('M9.6 16.2 5.4 12l-1.4 1.4 5.6 5.6 12-12L20.2 5.6z'))
  return svg
}

/** 札の 2 行目。アルバムとシングルはアーティスト名を押せる形に、プレイリストは曲数をそのまま */
function peekSub(collection) {
  if (collection.type === CollectionType.PLAYLIST) return [document.createTextNode(collection.subtitle)]
  const artist =
    collection.type === CollectionType.ALBUM
      ? collection.ownArtist ?? collection.trackArtists.join(', ')
      : collection.tracks[0]?.artist ?? ''
  return artistLinks(artist)
}

function pencilIcon() {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
  svg.setAttribute('viewBox', '0 0 24 24')
  svg.setAttribute('aria-hidden', 'true')
  svg.setAttribute('fill', 'none')
  svg.setAttribute('stroke', 'currentColor')
  svg.setAttribute('stroke-width', '1.8')
  svg.setAttribute('stroke-linecap', 'round')
  svg.setAttribute('stroke-linejoin', 'round')
  const path = document.createElementNS('http://www.w3.org/2000/svg', 'path')
  path.setAttribute('d', 'M4 20h4L19 9l-4-4L4 16zM13 7l4 4')
  svg.append(path)
  return svg
}

function pathEl(d) {
  const path = document.createElementNS('http://www.w3.org/2000/svg', 'path')
  path.setAttribute('d', d)
  path.setAttribute('fill', 'currentColor')
  return path
}

const TYPE_KEY = 'hamon.shelf-types'
const TYPE_LABELS = {
  [CollectionType.PLAYLIST]: 'Playlist',
  [CollectionType.ALBUM]: 'Album',
  [CollectionType.SINGLE]: 'Single'
}

/** 前回選んでいた種類。初めて開いたとき（記録が無いとき）は全部を並べる */
function loadTypes() {
  const all = Object.keys(TYPE_LABELS)
  try {
    const saved = JSON.parse(localStorage.getItem(TYPE_KEY) ?? 'null')
    if (Array.isArray(saved)) return new Set(saved.filter((type) => all.includes(type)))
  } catch {
    // 壊れていたら全部を並べる
  }
  return new Set(all)
}

function saveTypes(types) {
  try {
    localStorage.setItem(TYPE_KEY, JSON.stringify([...types]))
  } catch {
    // 保存できなくても、開いている間は効いている
  }
}

/** 広げる前に用意しておくジャケットの数（広げた並びの最初の数段ぶん） */
const PREPARE_CARDS = 32
/** 用意に待つのはここまで（これより遅いときは、用意が済んでいなくても動かし始める） */
const PREPARE_LIMIT = 300

const FOLDED_KEY = 'hamon.shelf-folded'

function loadFolded() {
  try {
    return localStorage.getItem(FOLDED_KEY) === 'true'
  } catch {
    return false
  }
}

function saveFolded(folded) {
  try {
    localStorage.setItem(FOLDED_KEY, String(folded))
  } catch {
    // 保存できなくても、開いている間は効いている
  }
}

/**
 * ジャケットを b の位置から a の位置へ見せる transform。
 * 位置だけを動かす（拡大縮小すると名前の文字まで伸び縮みして見えるため。大きさは開け閉めで変わらない）。
 */
function cardOffset(a, b) {
  return `translate(${a.x - b.x}px, ${a.y - b.y}px)`
}
