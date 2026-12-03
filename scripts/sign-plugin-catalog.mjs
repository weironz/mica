// Offline Ed25519 signing tool. PEM keys are read only from an explicit path.
import { createHash, createPublicKey, sign } from 'node:crypto'
import { readFileSync, writeFileSync } from 'node:fs'
import { pathToFileURL } from 'node:url'

function publicBytes(key) {
  const jwk = createPublicKey(key).export({format:'jwk'})
  if (jwk.crv !== 'Ed25519') throw new Error('Use an Ed25519 signing key')
  return Buffer.from(jwk.x, 'base64url').toString('base64')
}

export function release(key, publisher, source) {
  const sha256 = createHash('sha256').update(source).digest('hex')
  const message = Buffer.from('mica-package-v1\0' + sha256)
  return {publisher, public_key:publicBytes(key), sha256, signature:sign(null,message,key).toString('base64'), package:source}
}

export function index(key, releases) {
  const payload = JSON.stringify({version:1,releases})
  const bytes = Buffer.from('mica-catalog-v1\0' + payload)
  return {payload,signature:sign(null,bytes,key).toString('base64')}
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [command,keyPath,...args] = process.argv.slice(2)
  if (!keyPath || !['public','package','index'].includes(command)) {
    throw new Error('public KEY.pem | package KEY.pem PUBLISHER INPUT.micaext OUTPUT.json | index KEY.pem OUTPUT.json RELEASE.json ...')
  }
  const key = readFileSync(keyPath)
  if (command === 'public') {
    process.stdout.write(publicBytes(key) + '\n')
  } else if (command === 'package' && args.length === 3) {
    const [publisher,input,output] = args
    writeFileSync(output, JSON.stringify(release(key,publisher,readFileSync(input,'utf8'))) + '\n')
  } else if (command === 'index' && args.length >= 2) {
    const [output,...files] = args
    const releases = files.map(file => JSON.parse(readFileSync(file,'utf8')))
    writeFileSync(output, JSON.stringify(index(key,releases)) + '\n')
  } else {
    throw new Error('Invalid signing command arguments')
  }
}
