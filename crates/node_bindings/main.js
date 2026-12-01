const binding = require('./index.js')

const { MagicString } = binding
const generateDecodedMapRaw = MagicString.prototype.generateDecodedMap

// flat layout: [nLines, (nSegs, (k, v0..vk-1)*)*]
function decodeMappings(flat) {
  let i = 0
  const nLines = flat[i++]
  const lines = new Array(nLines)
  for (let l = 0; l < nLines; l++) {
    const n = flat[i++]
    const segs = new Array(n)
    for (let s = 0; s < n; s++) {
      const k = flat[i++]
      segs[s] =
        k === 5
          ? [flat[i], flat[i + 1], flat[i + 2], flat[i + 3], flat[i + 4]]
          : [flat[i], flat[i + 1], flat[i + 2], flat[i + 3]]
      i += k
    }
    lines[l] = segs
  }
  return lines
}

MagicString.prototype.generateDecodedMap = function generateDecodedMap(
  options
) {
  const map = generateDecodedMapRaw.call(this, options)
  map.mappings = decodeMappings(map.mappings)
  return map
}

module.exports = binding
// explicit for cjs-module-lexer (esm named imports)
module.exports.MagicString = MagicString
