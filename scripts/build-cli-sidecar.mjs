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
const host = hostMatch[1]
const target = process.env.TAURI_ENV_TARGET_TRIPLE?.trim()
const triple = target || host
const isCrossCompile = triple !== host
const isWindows = triple.includes('windows')
const ext = isWindows ? '.exe' : ''

const cargoArgs = ['build', '--release']
if (isCrossCompile) {
  cargoArgs.push('--target', triple)
}
cargoArgs.push('--manifest-path', cliManifest)

execFileSync('cargo', cargoArgs, {
  cwd: root,
  stdio: 'inherit',
})

const source = isCrossCompile
  ? path.join(root, 'cli', 'target', triple, 'release', `colink${ext}`)
  : path.join(root, 'cli', 'target', 'release', `colink${ext}`)
const binariesDir = path.join(root, 'src-tauri', 'binaries')
const destination = path.join(binariesDir, `colink-${triple}${ext}`)

mkdirSync(binariesDir, { recursive: true })
copyFileSync(source, destination)
if (!isWindows) {
  chmodSync(destination, 0o755)
}

console.log(`Built CLI sidecar: ${path.relative(root, destination)}`)
