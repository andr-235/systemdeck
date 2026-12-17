// PROTOTYPE (issue #85): runs the built exe, waits for report.json, prints it.
import { spawn } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

const exe = resolve('src-tauri/target/debug/sd-tauri-windows-spike.exe')
if (!existsSync(exe)) {
  console.error(`exe not found: ${exe}`)
  process.exit(1)
}
const dir = mkdtempSync(join(tmpdir(), 'sd-proto-'))
const resultPath = join(dir, 'report.json')
const child = spawn(exe, [], {
  env: { ...process.env, SD_PROTO_RESULT: resultPath, SD_PROTO_EXIT: '1' },
  stdio: 'inherit'
})
const timeout = setTimeout(() => {
  console.error('probe timed out')
  child.kill()
  process.exit(1)
}, 90000)
child.on('exit', (code) => {
  clearTimeout(timeout)
  if (!existsSync(resultPath)) {
    console.error(`no report at ${resultPath} (exit ${code})`)
    process.exit(1)
  }
  const report = JSON.parse(readFileSync(resultPath, 'utf8'))
  console.log(JSON.stringify(report, null, 2))
})
