# strion

A fast string manipulator with source map generation.

## RoadMap

### Implemented

- [x] addSourcemapLocation
- [x] append
- [x] appendLeft
- [x] appendRight
- [x] clone
- [x] generateDecodedMap
- [x] generateMap
- [x] indent
- [x] insert
- [x] insertLeft
- [x] insertRight
- [x] move
- [x] overwrite
- [x] update
- [x] prepend
- [x] prependLeft
- [x] prependRight
- [x] remove
- [x] reset
- [x] slice
- [x] snip
- [x] toString
- [x] isEmpty
- [x] trimLines
- [x] trim
- [x] trimEnd
- [x] trimStart
- [x] hasChanged
- [x] replace
- [x] replaceAll

## Benchmarks

`pnpm bench` runs both libraries on identical, freshly constructed inputs
(`benchmark/bench.js`). The "transform" scenarios apply a bundler-like edit plan
(rename / wrap ~900 identifier occurrences) to magic-string's own 38KB bundle,
which also contains non-ascii characters.

### Hardware Overview

    Model Name: MacBook Pro
    Model Identifier: MacBookPro18,3
    Chip: Apple M1 Pro
    Total Number of Cores: 8 (6 performance and 2 efficiency)
    Memory: 16 GB

### Version Overview

    node: 24.12.0
    magic-string: 0.30.17
    strion: workspace

### Output

| Scenario                                                     | magic-string (µs) | strion (µs) | Speedup |
| ------------------------------------------------------------ | ----------------- | ----------- | ------- |
| api suite (66B, fresh instance)                              | 8.4               | 7.4         | 1.14x   |
| transform 38KB (891 edits) + toString                        | 319.1             | 240.8       | 1.33x   |
| transform 38KB + generateMap                                 | 642.9             | 275.7       | 2.33x   |
| transform 38KB + generateMap(hires)                          | 1034.2            | 486.5       | 2.13x   |
| transform 38KB + generateDecodedMap                          | 532.0             | 293.0       | 1.82x   |
| transform 384KB (8910 edits) + toString + generateMap(hires) | 15165.8           | 5255.9      | 2.89x   |
| indent 38KB                                                  | 316.5             | 95.2        | 3.32x   |
| trim + clone 38KB                                            | 66.9              | 45.4        | 1.48x   |

Per operation on a 384KB input (8910 chunks): `generateMap` 448µs vs 3464µs,
`generateDecodedMap` 669µs vs 2887µs, `indent` 741µs vs 19043µs, `clone` 137µs
vs 2241µs, `trim` 168µs vs 2200µs.

### Notes

- Every edit call (`overwrite`, `appendLeft`, ...) crosses the N-API boundary,
  which costs ~200ns per call regardless of the work done. Edit-only workloads
  are therefore bounded to roughly parity with the JS implementation; the gains
  come from everything that does real work per call (sourcemaps, `indent`,
  `trim`, `clone`, `toString`) and grow with input size.
- Indices are UTF-16 code unit offsets, like magic-string. An index that points
  inside a surrogate pair is clamped to the start of the character; lone
  surrogates in the input become U+FFFD.
- `generateDecodedMap` returns absolute segments (same as magic-string).
