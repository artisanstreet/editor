import assert from "node:assert/strict"
import { createRequire } from "node:module"
import { test } from "node:test"

const { chromium } = createRequire(new URL("../../extension/package.json", import.meta.url))("playwright-core")

test("the last pose and the audio chooser fit inside the preview at the two-column breakpoint", async (t) => {
  const browser = await chromium.launch()
  t.after(() => browser.close())
  const page = await browser.newPage({ viewport: { width: 901, height: 950 } })
  await page.goto(new URL("../../docs/daemon/avatars.html", import.meta.url).href)
  await page.locator("#groove").click()
  for (const height of [950, 640]) {
    await page.setViewportSize({ width: 901, height })
    const fits = await page.evaluate(() => {
      const last = document.querySelector("#poses button:last-child")!.getBoundingClientRect()
      const poses = document.querySelector("#poses")!.getBoundingClientRect()
      const pick = document.querySelector("#pickTrack")!
      return last.right <= poses.right && last.bottom <= poses.bottom && pick.scrollWidth <= pick.clientWidth
    })
    assert.ok(fits, `The last pose or the audio cue spills outside its control at 901 × ${height}`)
  }
})

test("both color values and the save focus ring fit at phone width", async (t) => {
  const browser = await chromium.launch()
  t.after(() => browser.close())
  const page = await browser.newPage({ viewport: { width: 320, height: 550 } })
  await page.goto(new URL("../../docs/daemon/avatars.html", import.meta.url).href)
  await page.locator("#save").focus()
  const fits = await page.evaluate(() => {
    const save = document.activeElement!
    const style = getComputedStyle(save)
    const ring = parseFloat(style.outlineOffset) + parseFloat(style.outlineWidth)
    const colors = [...document.querySelectorAll(".stop input[type=text]")]
    return save.getBoundingClientRect().right + ring <= innerWidth &&
      colors.length === 2 && colors.every(input => input.scrollWidth <= input.clientWidth)
  })
  assert.ok(fits)
})
