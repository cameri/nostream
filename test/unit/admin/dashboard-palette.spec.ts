import { expect } from 'chai'
import fs from 'fs'
import path from 'path'

// The admin console's stylesheet, without comments so they cannot be read as declarations.
const css = fs
  .readFileSync(path.join(process.cwd(), 'resources', 'admin', 'assets', 'dashboard.css'), 'utf-8')
  .replace(/\/\*[\s\S]*?\*\//g, '')

const rules = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map(([, selectors, body]) => ({
  selectors: selectors.split(',').map((selector) => selector.trim().replace(/\s+/g, ' ')),
  declarations: Object.fromEntries(
    body
      .split(';')
      .map((declaration) => declaration.split(':'))
      .filter((parts) => parts.length >= 2)
      .map(([property, ...value]) => [property.trim(), value.join(':').trim()]),
  ),
}))

// Later rules win, as in the cascade, for a selector that is listed as written.
const declarationsFor = (selector: string): Record<string, string> =>
  rules
    .filter((rule) => rule.selectors.includes(selector))
    .reduce((merged, rule) => ({ ...merged, ...rule.declarations }), {} as Record<string, string>)

const tokens = declarationsFor(".admin-dashboard.console-theme[data-theme='dark']")

const resolveColor = (value: string): string => {
  const token = /^var\((--[\w-]+)\)$/.exec(value)
  const color = token ? tokens[token[1]] : value
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(color ?? '')
  if (!hex) {
    throw new Error(`Cannot resolve the colour ${value}`)
  }
  return hex[1].length === 3 ? hex[1].replace(/./g, '$&$&') : hex[1]
}

// WCAG 2.1 relative luminance and contrast ratio.
const luminance = (hex: string): number => {
  const [r, g, b] = [0, 2, 4]
    .map((start) => parseInt(hex.slice(start, start + 2), 16) / 255)
    .map((channel) => (channel <= 0.03928 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4))
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}

const contrast = (foreground: string, background: string): number => {
  const [lighter, darker] = [luminance(foreground), luminance(background)].sort((a, b) => b - a)
  return (lighter + 0.05) / (darker + 0.05)
}

describe('admin console palette', () => {
  it('computes WCAG contrast ratios the way the spec does', () => {
    expect(contrast('ffffff', '000000')).to.be.closeTo(21, 0.01)
    expect(contrast('ffffff', 'ff2e88')).to.be.closeTo(3.5, 0.01)
  })

  for (const button of ['#login-button', '.btn-settings-apply:not(:disabled)', '#notifications-save-button']) {
    for (const state of ['', ':hover']) {
      it(`gives ${button}${state} text at least 4.5:1 contrast on its fill (WCAG AA)`, () => {
        const declarations = declarationsFor(`.admin-dashboard.console-theme ${button}${state}`)

        const ratio = contrast(resolveColor(declarations.color), resolveColor(declarations.background))

        expect(ratio).to.be.at.least(4.5)
      })
    }
  }
})
