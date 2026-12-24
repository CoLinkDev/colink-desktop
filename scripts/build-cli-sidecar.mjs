import { execFileSync } from 'node:child_process'
import { chmodSync, copyFileSync, mkdirSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const cliManifest = path.join(root, 'cli', 'Cargo.toml')
const rustcInfo = execFileSync('rustc', ['-vV'], { encoding: 'utf8' })
const hostMatch = rustcInfo.match(/^host:\s+(\S+)/m)
if (!hostMatch) {
  throw new Error('Could not determine rustc host triple')
}
const triple = hostMatch[1]
const isWindows = triple.includes('windows')
const ext = isWindows ? '.exe' : ''

execFileSync('cargo', ['build', '--release', '--manifest-path', cliManifest], {
  cwd: root,
  stdio: 'inherit',
})

const source = path.join(root, 'cli', 'target', 'release', `colink${ext}`)
const binariesDir = path.join(root, 'src-tauri', 'binaries')
const destination = path.join(binariesDir, `colink-${triple}${ext}`)

mkdirSync(binariesDir, { recursive: true })
copyFileSync(source, destination)
if (!isWindows) {
  chmodSync(destination, 0o755)
}

console.log(`Built CLI sidecar: ${path.relative(root, destination)}`)
