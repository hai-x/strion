const fs = require('fs')
const { Bench } = require('tinybench')
const { withCodSpeed } = require('@codspeed/tinybench-plugin')
const MagicString = require('magic-string')
const { MagicString: Strion } = require('strion')

const BANNER = `/**
 * I'M BANNER
 */
`
const CODE = `  ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789  `

// real-world input: magic-string's own bundle (~38KB, contains non-ascii)
const SOURCE = fs.readFileSync(require.resolve('magic-string'), 'utf8')
const SOURCE_10X = SOURCE.repeat(10)

const IDENTIFIERS = /\b(chunk|this|const|return|function)\b/g

// bundler-like edit plan: rename / wrap identifiers
const plan = src => {
  const edits = []
  for (const m of src.matchAll(IDENTIFIERS)) {
    edits.push([m.index, m.index + m[0].length, m[0]])
  }
  return edits
}
const EDITS = plan(SOURCE)
const EDITS_10X = plan(SOURCE_10X)

const transform = (Cons, src, edits) => {
  const s = new Cons(src)
  s.prepend('/* banner */\n')
  for (let i = 0; i < edits.length; i++) {
    const [start, end, word] = edits[i]
    if (word === 'this') s.overwrite(start, end, '_this')
    else if (word === 'chunk') s.prependLeft(start, '/*c*/')
    else if (word === 'const') s.appendRight(end, ' /*k*/')
    else if (word === 'return') s.appendLeft(start, '/*r*/')
    else s.overwrite(start, end, 'fn', { storeName: true })
  }
  s.append('\n/* footer */')
  return s
}

// consumers read the string, so force a flat string (JS builds a rope)
const flatten = str => str.charCodeAt(str.length >> 1)

const apiSuite = m => {
  m.overwrite(13, 16, BANNER)
  m.prepend(BANNER)
  m.prependLeft(3, BANNER)
  m.prependRight(3, BANNER)
  m.appendLeft(10, BANNER)
  m.appendRight(10, BANNER)
  m.append(BANNER)
  m.move(3, 5, 9)
  m.slice(3, 5)
  m.toString()
  m.indent('\t')
  m.trim()
  m.reset(3, 5)
  m.clone()
  m.replace('XYZ', '__REPLACED__')
  m.isEmpty()
  m.update(10, 13, '__REPLACED__')
  m.prepend(BANNER)
  m.generateMap()
  m.prepend(BANNER)
  m.generateDecodedMap()
}

const scenarios = {
  'api suite (66B, fresh instance)': Cons => apiSuite(new Cons(CODE)),
  'transform 38KB (891 edits) + toString': Cons =>
    flatten(transform(Cons, SOURCE, EDITS).toString()),
  'transform 38KB + generateMap': Cons =>
    transform(Cons, SOURCE, EDITS).generateMap(),
  'transform 38KB + generateMap(hires)': Cons =>
    transform(Cons, SOURCE, EDITS).generateMap({ hires: true }),
  'transform 38KB + generateDecodedMap': Cons =>
    transform(Cons, SOURCE, EDITS).generateDecodedMap(),
  'transform 384KB (8910 edits) + toString + generateMap(hires)': Cons => {
    const s = transform(Cons, SOURCE_10X, EDITS_10X)
    flatten(s.toString())
    s.generateMap({ hires: true })
  },
  'indent 38KB': Cons => new Cons(SOURCE).indent('  ').toString(),
  'trim + clone 38KB': Cons =>
    new Cons(`\n\n  ${SOURCE}  \n\n`).trim().clone().toString()
}

const libs = [
  ['magic-string', MagicString],
  ['strion', Strion]
]

const bench = withCodSpeed(new Bench({ name: 'Bench', time: 500 }))

for (const [scenario, run] of Object.entries(scenarios)) {
  for (const [lib, Cons] of libs) {
    // CI (codspeed) only tracks strion
    if (process.env.CI && lib === 'magic-string') continue
    bench.add(`${lib} | ${scenario}`, () => run(Cons))
  }
}

;(async () => {
  await bench.run()
  const rows = {}
  for (const r of bench.table()) {
    const [lib, scenario] = r['Task Name'].split(' | ')
    rows[scenario] ??= {}
    rows[scenario][lib] = r['Average Time (ns)'] / 1000
  }
  const table = Object.entries(rows).map(([scenario, t]) => {
    const js = t['magic-string']
    const rs = t['strion']
    return {
      Scenario: scenario,
      'magic-string (µs)': js ? js.toFixed(1) : '-',
      'strion (µs)': rs.toFixed(1),
      Speedup: js ? `${(js / rs).toFixed(2)}x` : '-'
    }
  })
  console.table(table)
})()
