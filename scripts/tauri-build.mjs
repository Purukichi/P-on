/**
 * Tauri 版の配布物を作る（npm run tauri:build）。
 *
 * 1. 更新用の署名鍵を読み、tauri build に渡す。
 *    インストーラと一緒に、その署名（.sig）が出来る。
 * 2. 自動更新が見に行く latest.json を、インストーラの横に書く。
 *
 * リリースには、インストーラと latest.json を添付する。
 * 鍵はリポジトリの外に置く。
 *   既定: ~/.tauri/pmp1-updater.key（パスワードなし）
 *   別の場所: 環境変数 TAURI_SIGNING_PRIVATE_KEY に中身かパスを入れる
 * 鍵をなくすと、今の版を入れている人へ更新を届けられなくなる。
 *
 * 引数はそのまま tauri build に渡す（例: --config で一時的に設定を足す）。
 */
import { spawnSync } from 'node:child_process'
import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const { version } = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'))

const env = { ...process.env }
if (!env.TAURI_SIGNING_PRIVATE_KEY) {
  const keyPath = join(homedir(), '.tauri', 'pmp1-updater.key')
  if (!existsSync(keyPath)) {
    console.error(`更新用の署名鍵が見つかりません: ${keyPath}`)
    process.exit(1)
  }
  env.TAURI_SIGNING_PRIVATE_KEY = readFileSync(keyPath, 'utf8').trim()
}
env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ??= ''

const build = spawnSync('npx', ['tauri', 'build', ...process.argv.slice(2)], {
  cwd: root,
  env,
  stdio: 'inherit',
  shell: true
})
if (build.status !== 0) process.exit(build.status ?? 1)

const nsis = join(root, 'src-tauri', 'target', 'release', 'bundle', 'nsis')
const installer = `PMP1_${version}_x64-setup.exe`
const signature = join(nsis, `${installer}.sig`)
if (!existsSync(signature)) {
  console.error(`署名が出来ていません: ${signature}`)
  process.exit(1)
}

const latest = {
  version,
  notes: '',
  pub_date: new Date().toISOString(),
  platforms: {
    'windows-x86_64': {
      signature: readFileSync(signature, 'utf8').trim(),
      url: `https://github.com/Purukichi/P-on/releases/download/${version}/${installer}`
    }
  }
}
writeFileSync(join(nsis, 'latest.json'), `${JSON.stringify(latest, null, 2)}\n`)
console.log(`latest.json を書きました: ${join(nsis, 'latest.json')}`)
