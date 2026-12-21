import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import { test } from "node:test"
import { runInNewContext } from "node:vm"

const studio = readFileSync(new URL("../../docs/daemon/avatars.html", import.meta.url), "utf8")
const detector = studio.slice(studio.indexOf("function rhythm("), studio.indexOf("function demoBeat("))
const rhythm = runInNewContext(detector + "rhythm") as (samples: Float32Array, rate: number) => Array<{ time: number, bpm: number }>
const rate = 16000

test("Groove keeps moving over a loud bass line and syncopated drums", () => {
  let seed = 137
  const samples = Float32Array.from({ length: rate * 40 }, (_, i) => {
    const t = i / rate
    const beat = t * 148 / 60
    const phase = t * 2 * Math.PI
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0
    const noise = seed / 2147483648 - 1
    const bass = .55 * Math.sin(phase * 62) + .28 * Math.sin(phase * 93)
    const kick = .47 * Math.sin(phase * 49) * Math.exp(-12 * (beat % 1))
    const hat = .36 * Math.exp(-30 * (beat % (t > 23 && t < 35 ? 1.5 : 1)))
    return Math.tanh(2 * (bass + kick + noise * (.07 + hat)))
  })
  const beats = rhythm(samples, rate).filter(b => b.time >= 29 && b.time < 33)
  assert.ok(beats.length >= 8)
  assert.ok(beats.every(b => Math.abs(b.bpm - 148) < 2))
})

test("Silence and a sustained tone leave the avatar still", () => {
  const samples = new Float32Array(rate * 12)
  assert.equal(rhythm(samples, rate).length, 0)
  assert.equal(rhythm(samples.map((_, i) => Math.sin(i * 880 * Math.PI / rate)), rate).length, 0)
})
