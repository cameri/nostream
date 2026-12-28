import { expect } from 'chai'
import { readdirSync, readFileSync } from 'fs'
import { join } from 'path'

const resourcesDir = join(__dirname, '..', '..', '..', 'resources')

// The relay sends style-src without 'unsafe-inline', so a browser refuses
// any style attribute or style block in the pages it serves.
describe('static pages', () => {
  const pages = readdirSync(resourcesDir).filter((name) => name.endsWith('.html'))

  it('finds the pages to check', () => {
    expect(pages).to.include('terms.html')
  })

  for (const page of pages) {
    it(`${page} has no inline style that the content security policy would refuse`, () => {
      const html = readFileSync(join(resourcesDir, page), 'utf8')

      expect(html).to.not.match(/\sstyle\s*=/i)
      expect(html).to.not.match(/<style[\s>]/i)
    })
  }
})
