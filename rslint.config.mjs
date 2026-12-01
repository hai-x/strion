import { defineConfig, globalIgnores, globals, js, rstestPlugin } from '@rslint/core'

export default defineConfig([
  globalIgnores([
    'target/**',
    'dist/**',
    'node_modules/**',
    'crates/node_bindings/index.js',
    'crates/node_bindings/index.d.ts',
    'crates/node_bindings/browser.js',
    'crates/node_bindings/node_bindings.wasi.cjs',
    'crates/node_bindings/node_bindings.wasi-browser.js',
    'crates/node_bindings/wasi-worker.mjs',
    'crates/node_bindings/wasi-worker-browser.mjs'
  ]),
  js.configs.recommended,
  {
    files: ['**/*.js'],
    languageOptions: {
      sourceType: 'commonjs',
      globals: globals.node
    }
  },
  {
    files: ['**/*.mjs'],
    languageOptions: {
      sourceType: 'module',
      globals: globals.node
    }
  },
  {
    files: ['__tests__/**'],
    ...rstestPlugin.configs.env
  }
])
