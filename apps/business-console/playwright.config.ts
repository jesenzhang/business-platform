import { defineConfig, devices } from '@playwright/test'

const live = Boolean(process.env.CONTRACT_BROWSER_API)
const port = Number(process.env.CONTRACT_BROWSER_PORT ?? '4173')
if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('Invalid Playwright server port')
const baseURL = `http://127.0.0.1:${port}`

export default defineConfig({
  testDir: './e2e',
  outputDir: live ? './test-results/contracts' : './test-results',
  use: { baseURL, ...devices['Desktop Chrome'], ...(live && { trace: 'retain-on-failure' }) },
  webServer: {
    command: `npm run dev -- --host 127.0.0.1 --port ${port} --strictPort`,
    url: baseURL,
    reuseExistingServer: !live,
  },
})
