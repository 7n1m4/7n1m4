import { defineConfig } from 'vitest/config'

// Thresholds are evaluated only here, over the aggregate of every project below.
// Measured aggregate: statements 45, branches 39, functions 45, lines 47.
export default defineConfig({
  test: {
    projects: [
      'packages/live2d-runtime',
      'packages/nan0-runtime',
    ],
    coverage: {
      provider: 'v8',
      reporter: ['text-summary', 'json', 'html', 'lcov'],
      reportsDirectory: './coverage',
      thresholds: {
        statements: 43,
        branches: 37,
        functions: 43,
        lines: 45,
      },
    },
  },
})
