// Exercise the offline publisher and catalog CLI in a disposable test directory.
import assert from 'node:assert/strict'
import { generateKeyPairSync, verify, createHash } from 'node:crypto'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { execFileSync, spawnSync } from 'node:child_process'
const dir = mkdtempSync(join(tmpdir(),'mica-catalog-signing-test-'))
try {
  const tool = fileURLToPath(new URL('./sign-plugin-catalog.mjs',import.meta.url))
  const run = (...args) => execFileSync(process.execPath,[tool,...args],{encoding:'utf8'}).trim()
  const makeKey = name => {
    const key = generateKeyPairSync('ed25519')
    const path = join(dir,name+'.pem')
    writeFileSync(path,key.privateKey.export({format:'pem',type:'pkcs8'}),{mode:0o600})
    return {path,key:key.publicKey}
  }
  const author = makeKey('publisher'), curator = makeKey('catalog')
  const signedPackage = join(dir,'release.json'), signedIndex = join(dir,'catalog.json')
  const builtIn = JSON.parse(readFileSync(new URL('../crates/mica-client/catalog/sample.json',import.meta.url),'utf8'))
  const raw = JSON.parse(builtIn.payload).releases[0].package
  const pkgPath = join(dir,'paper.micaext')
  writeFileSync(pkgPath,raw)
  run('package',author.path,'sample.test',pkgPath,signedPackage)
  run('index',curator.path,signedIndex,signedPackage)
  const index = JSON.parse(readFileSync(signedIndex,'utf8'))
  assert(verify(null,Buffer.from('mica-catalog-v1\0'+index.payload),curator.key,Buffer.from(index.signature,'base64')))
  const item = JSON.parse(index.payload).releases[0]
  assert.equal(item.sha256,createHash('sha256').update(raw).digest('hex'))
  assert.equal(item.public_key,run('public',author.path))
  assert(verify(null,Buffer.from('mica-package-v1\0'+item.sha256),author.key,Buffer.from(item.signature,'base64')))
  assert(!verify(null,Buffer.from('mica-package-v1\0'+item.sha256),curator.key,Buffer.from(item.signature,'base64')))
  assert(!readFileSync(signedIndex,'utf8').includes('PRIVATE KEY'))
  const crate = fileURLToPath(new URL('../crates/mica-client/',import.meta.url))
  const build = join(dir,process.platform === 'win32' ? 'catalog-build.exe' : 'catalog-build')
  execFileSync('rustc',['--edition=2024',join(crate,'build.rs'),'-o',build])
  const env = {...process.env,OUT_DIR:dir,MICA_PLUGIN_CATALOG_FILE:signedIndex,MICA_PLUGIN_CATALOG_PUBLIC_KEY:run('public',curator.path)}
  const buildLog = execFileSync(build,[],{cwd:crate,env,encoding:'utf8'})
  assert(buildLog.includes('MICA_BUNDLED_CATALOG_CHANNEL=distribution'))
  assert(buildLog.includes('MICA_BUNDLED_CATALOG_KEY='+env.MICA_PLUGIN_CATALOG_PUBLIC_KEY))
  assert.deepEqual(readFileSync(join(dir,'extension-catalog.json')),readFileSync(signedIndex))
  env.MICA_PLUGIN_CATALOG_PUBLIC_KEY = 'invalid public key'
  assert.notEqual(spawnSync(build,[],{cwd:crate,env}).status,0)
  delete env.MICA_PLUGIN_CATALOG_PUBLIC_KEY
  assert.notEqual(spawnSync(build,[],{cwd:crate,env}).status,0)
  console.log('verified both signing identities, package digest, injected distribution catalog and rejection of incomplete build configuration')
} finally { rmSync(dir,{recursive:true,force:true}) }
