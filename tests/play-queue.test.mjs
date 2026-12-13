import { test } from 'node:test'
import assert from 'node:assert/strict'
import { PlayQueue } from '../src/renderer/src/core/PlayQueue.js'

const tracks = Array.from({ length: 5 }, (_, i) => ({ id: `t${i}` }))

test('シャッフル中は一巡しても止まらず、各巡で全曲を1回ずつ鳴らす', () => {
  const queue = new PlayQueue()
  queue.shuffle = true
  queue.replace(tracks, 0)

  const played = [queue.current.id]
  for (let i = 0; i < 5 * 20; i += 1) {
    const next = queue.next()
    assert.ok(next, `${i + 1} 曲目で止まった`)
    played.push(next.id)
  }
  // 1巡目は全曲が1回ずつ
  assert.equal(new Set(played.slice(0, 5)).size, 5)
  // 巡の継ぎ目でも同じ曲が続かない
  for (let i = 1; i < played.length; i += 1) assert.notEqual(played[i], played[i - 1])
})

test('シャッフル中に途中の曲を選んでも、そこから全曲を巡る', () => {
  const queue = new PlayQueue()
  queue.shuffle = true
  queue.replace(tracks, 0)
  queue.next()
  queue.next()
  queue.jumpTo('t3')

  const played = [queue.current.id]
  for (let i = 0; i < 4; i += 1) played.push(queue.next().id)
  assert.equal(new Set(played).size, 5)
})

test('シャッフルでないときは、ループなしなら最後で止まる', () => {
  const queue = new PlayQueue()
  queue.replace(tracks, 3)
  assert.equal(queue.next().id, 't4')
  assert.equal(queue.next(), null)
})

test('1曲だけのシャッフルは、ループなしなら止まる', () => {
  const queue = new PlayQueue()
  queue.shuffle = true
  queue.replace([{ id: 'only' }], 0)
  assert.equal(queue.next(), null)
})
