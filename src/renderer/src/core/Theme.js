/**
 * 配色。ライトモードはやめ、常にナイト（<html data-theme="night">）で表示する。
 * 以前の版で保存した選択（localStorage の hamon.theme）は読まない。
 * 実際の配色は CSS（theme.css の [data-theme='night']）が持つ。
 */
export class Theme {
  constructor() {
    document.documentElement.dataset.theme = 'night'
  }

  get current() {
    return 'night'
  }

  get isNight() {
    return true
  }
}
