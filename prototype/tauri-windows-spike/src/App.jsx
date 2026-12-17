import { useEffect, useState } from 'react'
import { invoke, Channel } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

// PROTOTYPE for issue #85. Throwaway measurement code.

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

async function waitFor(predicate, timeoutMs) {
  const start = performance.now()
  while (!predicate()) {
    if (performance.now() - start > timeoutMs) return false
    await sleep(10)
  }
  return true
}

async function captureReject(fn) {
  try {
    const value = await fn()
    return { resolved: value }
  } catch (e) {
    let json = null
    try {
      json = JSON.stringify(e)
    } catch {
      json = '<unserializable>'
    }
    return {
      rejected: true,
      typeof: typeof e,
      isError: e instanceof Error,
      name: e && typeof e === 'object' ? e.name : null,
      message: e && typeof e === 'object' && 'message' in e ? e.message : null,
      string: String(e),
      json,
      ownKeys: e && typeof e === 'object' ? Object.keys(e) : []
    }
  }
}

function summarize(arrivals, totalMs, rustSendMs, seqs, count) {
  const gaps = []
  for (let i = 1; i < arrivals.length; i++) gaps.push(arrivals[i] - arrivals[i - 1])
  gaps.sort((a, b) => a - b)
  const avgGap = gaps.length ? gaps.reduce((a, b) => a + b, 0) / gaps.length : null
  const p95Gap = gaps.length ? gaps[Math.min(gaps.length - 1, Math.floor(gaps.length * 0.95))] : null
  const maxGap = gaps.length ? gaps[gaps.length - 1] : null
  const ordered = seqs.length === count && seqs.every((s, i) => s === i)
  return {
    count,
    received: arrivals.length,
    total_ms: +totalMs.toFixed(2),
    rust_send_ms: rustSendMs,
    avg_gap_ms: avgGap == null ? null : +avgGap.toFixed(3),
    p95_gap_ms: p95Gap == null ? null : +p95Gap.toFixed(3),
    max_gap_ms: maxGap == null ? null : +maxGap.toFixed(3),
    ordered
  }
}

async function benchEvents(count, size) {
  const arrivals = []
  const seqs = []
  const unlisten = await listen('probe:event', (e) => {
    arrivals.push(performance.now())
    seqs.push(e.payload.seq)
  })
  const t0 = performance.now()
  const rustSendMs = await invoke('probe_perf_events', { count, size })
  const all = await waitFor(() => arrivals.length >= count, 15000)
  const totalMs = performance.now() - t0
  await unlisten()
  return { ...summarize(arrivals, totalMs, rustSendMs, seqs, count), all_received: all }
}

async function benchChannel(count, size) {
  const arrivals = []
  const seqs = []
  const channel = new Channel()
  channel.onmessage = (payload) => {
    arrivals.push(performance.now())
    seqs.push(payload.seq)
  }
  const t0 = performance.now()
  const rustSendMs = await invoke('probe_perf_channel', { channel, count, size })
  const all = await waitFor(() => arrivals.length >= count, 15000)
  const totalMs = performance.now() - t0
  return { ...summarize(arrivals, totalMs, rustSendMs, seqs, count), all_received: all }
}

async function probeRejects() {
  return {
    unknown_command: await captureReject(() => invoke('definitely_unknown_command_xyz', {})),
    bad_arg_type: await captureReject(() => invoke('probe_args', { count: 'not-a-number' })),
    missing_arg: await captureReject(() => invoke('probe_args', {})),
    rust_err_command: await captureReject(() => invoke('probe_err'))
  }
}

async function probeWindowSequence() {
  const events = []
  const t0 = performance.now()
  const stamp = (key, value) => {
    events.push({ t: +(performance.now() - t0).toFixed(1), key, value })
  }
  const onVisibility = () => stamp('visibilitychange', document.visibilityState)
  const onFocus = () => stamp('focus', document.hasFocus())
  const onBlur = () => stamp('blur', document.hasFocus())
  document.addEventListener('visibilitychange', onVisibility)
  window.addEventListener('focus', onFocus)
  window.addEventListener('blur', onBlur)

  let ticks = 0
  const tickTimes = []
  const tickStart = performance.now()
  const interval = setInterval(() => {
    ticks++
    tickTimes.push(+(performance.now() - tickStart).toFixed(1))
  }, 50)

  let rustEvents = null
  let rustError = null
  try {
    rustEvents = await invoke('probe_window_sequence')
  } catch (e) {
    rustError = String(e)
  }
  clearInterval(interval)
  stamp('sequence_returned', { visibilityState: document.visibilityState, hasFocus: document.hasFocus() })
  document.removeEventListener('visibilitychange', onVisibility)
  window.removeEventListener('focus', onFocus)
  window.removeEventListener('blur', onBlur)

  return {
    elapsed_ms: +(performance.now() - t0).toFixed(1),
    js_events: events,
    timer_ticks: ticks,
    timer_tick_times: tickTimes,
    rust_events: rustEvents,
    rust_error: rustError
  }
}

async function runAll() {
  const report = {
    prototype: 'issue #85 throwaway spike',
    started_at: new Date().toISOString(),
    user_agent: navigator.userAgent
  }

  report.origin = {
    location_origin: location.origin,
    location_href: location.href,
    webview: await invoke('probe_webview')
  }

  report.rejects = await probeRejects()

  report.perf = { payload_pad_bytes: 2048, message_count: 200, rounds: [] }
  await benchEvents(20, 2048)
  await benchChannel(20, 2048)
  for (let round = 1; round <= 3; round++) {
    const events = await benchEvents(200, 2048)
    const channel = await benchChannel(200, 2048)
    report.perf.rounds.push({ round, events, channel })
  }

  report.window_visibility = await probeWindowSequence()

  report.system = await invoke('run_system_probes')

  report.finished_at = new Date().toISOString()
  const saved = await invoke('probe_write_report', { result: report })
  report.saved_to = saved
  return report
}

let started = false

export default function App() {
  const [state, setState] = useState({ phase: 'running', report: null, error: null })

  useEffect(() => {
    if (started) return
    started = true
    runAll()
      .then((report) => setState({ phase: 'done', report, error: null }))
      .catch((e) => setState({ phase: 'error', report: null, error: String(e) }))
  }, [])

  return (
    <main style={{ fontFamily: 'system-ui, sans-serif', padding: 16 }}>
      <h1>SystemDeck Tauri/Windows spike — PROTOTYPE (#85)</h1>
      <p>Throwaway probe. Results are written to JSON and shown below.</p>
      <p>Status: {state.phase}</p>
      {state.error && <pre style={{ color: 'crimson' }}>{state.error}</pre>}
      {state.report && (
        <pre style={{ whiteSpace: 'pre-wrap', fontSize: 12 }}>
          {JSON.stringify(state.report, null, 2)}
        </pre>
      )}
    </main>
  )
}
