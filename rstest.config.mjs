import { defineConfig } from '@rstest/core'

export default defineConfig({
  globals: true,
  include: ['__tests__/**/*.?(c|m)[jt]s?(x)'],
  output: {
    externals: ['strion']
  }
})
