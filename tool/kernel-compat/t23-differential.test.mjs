import assert from 'node:assert/strict'
import { once } from 'node:events'
import net from 'node:net'
import { test } from 'node:test'
import { setImmediate } from 'node:timers/promises'
import { openTunnel, tunnelFailure } from './process.mjs'
import { startEchoServer, startNode } from './t23-differential.mjs'

async function fixture(t) {
  const echo = await startEchoServer()
  const node = await startNode({ echoPort: echo.port })
  t.after(() => Promise.all([node.close(), echo.close()]))
  return { node, echo }
}

async function sendSplit(node, port, prefix, rest) {
  const socket = net.connect(node.port, '127.0.0.1')
  try {
    const head = once(socket, 'data')
    socket.write(`CONNECT site.test:${port} HTTP/1.1\r\nHost: site.test\r\n\r\n${prefix}`)
    const [reply] = await head
    assert.match(reply.toString(), /^HTTP\/1.1 200 /)
    socket.write(rest)
    let response = ''
    for await (const chunk of socket) response += chunk
    return response
  } finally {
    socket.destroy()
  }
}

const post = 'POST /probe HTTP/1.1\r\nHost: site.test\r\nContent-Length: 17\r\n\r\n{"marker":"case"}'

test('a fragmented HEAD probe never increments the traffic counters', { timeout: 5000 }, async t => {
  const { node, echo } = await fixture(t)
  const reply = await sendSplit(node, echo.port, 'HE', 'AD /generate_204 HTTP/1.1\r\nHost: probe\r\n\r\n')
  assert.match(reply, /^HTTP\/1.1 204 /)
  assert.equal(node.connects(), 0)
})

test('only the configured local echo port can receive tunnel data', { timeout: 5000 }, async t => {
  const { node, echo } = await fixture(t)
  const other = await startEchoServer()
  t.after(() => other.close())
  assert.equal(await sendSplit(node, other.port, 'PO', post.slice(2)), '')
  assert.equal(node.connects(), 0)
  const reply = await sendSplit(node, echo.port, 'PO', post.slice(2))
  assert.match(reply, /"marker":"case"/)
  assert.equal(node.connects(), 1)
})

test('closing an already closed echo does not wait for a second close event', { timeout: 5000 }, async t => {
  const { node, echo } = await fixture(t)
  const tunnel = await openTunnel({ host: '127.0.0.1', port: node.port, target: echo })
  assert.equal(tunnel.error, null)
  assert.match(await tunnel.write(post, 2000), /"marker":"case"/)
  await tunnel.close()
  await setImmediate()
  const closed = await Promise.race([tunnel.close().then(() => true), setImmediate(false)])
  assert.equal(closed, true)
})

test('a CONNECT rejection delivered with FIN retains the HTTP status', { timeout: 5000 }, async t => {
  const server = net.createServer(socket => {
    socket.once('data', () => socket.end('HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n'))
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  t.after(() => new Promise(resolve => server.close(resolve)))
  const tunnel = await openTunnel({
    host: '127.0.0.1',
    port: server.address().port,
    target: { host: 'site.test', port: 443 },
    connectTimeoutMs: 1000,
  })
  assert.equal(tunnel.error, null)
  assert.equal(tunnel.response.status, 403)
  await tunnel.close()
})

async function connectedTunnel(t, onRequest) {
  const server = net.createServer(socket => {
    socket.once('data', () => {
      socket.write('HTTP/1.1 200 Connection Established\r\n\r\n')
      socket.once('data', () => onRequest(socket))
    })
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  t.after(() => new Promise(resolve => server.close(resolve)))
  const tunnel = await openTunnel({
    host: '127.0.0.1',
    port: server.address().port,
    target: { host: 'site.test', port: 443 },
  })
  assert.equal(tunnel.error, null)
  return tunnel
}

test('a proxy closing a CONNECT tunnel after accepting it is distinct from a timeout', { timeout: 5000 }, async t => {
  const tunnel = await connectedTunnel(t, socket => socket.end())
  try {
    await assert.rejects(tunnel.write(post, 1000), error => tunnelFailure(error) === 'closed')
  } finally {
    await tunnel.close()
  }
})

test('a silent CONNECT tunnel still times out', { timeout: 5000 }, async t => {
  const tunnel = await connectedTunnel(t, () => {})
  try {
    await assert.rejects(tunnel.write(post, 100), error => tunnelFailure(error) === 'timeout')
  } finally {
    await tunnel.close()
  }
})

test('a partial echo followed by FIN cannot count as a blocked route', { timeout: 5000 }, async t => {
  const tunnel = await connectedTunnel(t, socket => socket.end('HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nabc'))
  try {
    await assert.rejects(tunnel.write(post, 1000), error => tunnelFailure(error) === 'incomplete-response')
  } finally {
    await tunnel.close()
  }
})

test('a complete UTF-8 echo delivered with FIN is measured in bytes', { timeout: 5000 }, async t => {
  const response = 'HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\n回声'
  const tunnel = await connectedTunnel(t, socket => socket.end(response))
  try {
    assert.equal(await tunnel.write(post, 1000), response)
  } finally {
    await tunnel.close()
  }
})
