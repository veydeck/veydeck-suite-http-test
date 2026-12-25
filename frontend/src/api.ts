export interface Field {
  name: string
  value: string
}

export interface RequestSpec {
  method: string
  url: string
  query: Field[]
  headers: Field[]
  headersConfigured?: boolean
  body: string | null
  jsonBody: boolean
  skipTlsVerification: boolean
  timeoutMs: number
}

export interface SavedRequest {
  id: string
  name: string
  request: RequestSpec
}

export interface Step {
  requestId: string
  extract: { name: string; pointer: string }[]
}

export interface SavedScenario {
  id: string
  name: string
  steps: Step[]
}

type StepMessage = Pick<Preview, 'headers' | 'body' | 'truncated' | 'file'>

export interface MissingVariable {
  field: 'host' | 'path' | 'query' | 'headers' | 'body'
  name: string
}

export interface RunPreview {
  name: string
  steps: { name: string; method: string; url: string; runtime: boolean }[]
}

export interface ScenarioStepResult {
  missingVariable?: MissingVariable
  method: string
  url: string
  request: StepMessage | null
  response: StepMessage | null
  references: string[]
  rules: Step['extract']
  name: string
  status: number | null
  elapsedMs: number | null
  error: string | null
  extracted: Record<string, string>
}

/** 当前套件实例保存的环境变量集。 */
export interface SavedEnvironment {
  id: string
  name: string
  variables: Record<string, string>
}
export const DEFAULT_ENVIRONMENT_ID = 'default'

/** 请求栏中的地址组成部分和原始查询串。 */
export interface RequestAddress {
  protocol?: 'http' | 'https'
  host: string
  path: string
  rawQuery?: string
}

/** 拆分 HTTP(S) 地址，保留原始路径、变量和查询串的转义。 */
export function splitRequestAddress(value: string): RequestAddress {
  const prefix = /^(https?):\/\//i.exec(value)
  const address = prefix ? value.slice(prefix[0].length) : value
  const hostEnd = address.search(/[/?#]/)
  const host = hostEnd < 0 ? address : address.slice(0, hostEnd)
  const tail = hostEnd < 0 ? '' : address.slice(hostEnd)
  const queryStart = tail.indexOf('?')
  const path = (queryStart < 0 ? tail : tail.slice(0, queryStart)) || '/'
  return {
    protocol: prefix ? (prefix[1]?.toLowerCase() === 'http' ? 'http' : 'https') : undefined,
    host,
    path: path.startsWith('/') ? path : `/${path}`,
    rawQuery: queryStart < 0 ? undefined : tail.slice(queryStart + 1),
  }
}

/** 在参数编辑器中显示查询串，保留重复键顺序。 */
export function queryFields(rawQuery: string | undefined): Field[] {
  return Array.from(new URLSearchParams(rawQuery), ([name, value]) => ({ name, value }))
}

// 只有收到目标 HTTP 响应时才有状态码，连接诊断独立于套件 API 错误。
export type SendOutcome = ({ kind: 'response' } & Preview) | { kind: 'failure'; error: string }

export interface Preview {
  status: number
  bodyBytes: number
  elapsedMs: number
  headers: Field[]
  body: string
  truncated: boolean
  file?: { name: string; contentType: string | null; size: number | null }
  downloadId?: string
}

/** 单次请求记录中保留的执行摘要。 */
export interface RequestRecord {
  name: string | null
  environmentName: string | null
  id: string
  method: string
  url: string | null
  launchedAtMs: number
  elapsedMs: number
  status: number | null
  error: string | null
}

export interface RunLimits {
  concurrency: number
  durationSecs: number
  rpsLimit: number
}

export interface Run {
  id: string
  name: string
  status: string
  launched: number
  launchedAtMs: number
  metrics: {
    options?: RunLimits | null
    scenario: boolean
    activeUsers: number
    peakUsers: number
    peakRequests: number
    interruptedIterations: number
    averageMs: number
    elapsedSecs: number
    requests: number
    errors: number
    rps: number
    errorRate: number
    p50Ms: number
    p95Ms: number
    p99Ms: number
    statuses: Record<number, number>
    errorKinds: Record<string, number>
    iterations: number
    successfulIterations: number
    iterationSuccessRate: number
    steps: { name: string; requests: number; errors: number; averageMs: number; p95Ms: number }[]
  } | null
}

export type HistoryEntry =
  | (RequestRecord & { kind: 'request' })
  | (Pick<Run, 'id' | 'name' | 'status' | 'launchedAtMs'> & { kind: 'run' })

export interface HistoryPage {
  entries: HistoryEntry[]
  nextCursor: string | null
}

/** 解析当前套件路径下的 API 地址。 */
export function apiUrl(path: string) {
  return new URL(`api/${path}`, window.location.href)
}

/** 使用套件相对路径访问 API，兼容 Veydeck 的子路径代理。 */
export async function api<T>(path: string, method = 'GET', body?: unknown): Promise<T> {
  const response = await fetch(apiUrl(path), {
    method,
    headers: body === undefined ? undefined : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  })
  if (!response.ok) {
    const details = await response.json().catch(() => null)
    throw new Error(details?.error ?? `HTTP ${response.status}`, {
      cause: details?.missingVariable,
    })
  }
  const text = await response.text()
  return (text.length ? JSON.parse(text) : undefined) as T
}

/** 补上请求编辑器的初始请求头，保留已设置的同名值。 */
export function withDefaultRequestHeaders(headers: Field[]): Field[] {
  const names = new Set(headers.map((header) => header.name.toLowerCase()))
  const defaults = [
    { name: 'Accept', value: '*/*' },
    { name: 'User-Agent', value: 'Veydeck-HTTP-Test' },
  ]
  return [...headers, ...defaults.filter((header) => !names.has(header.name.toLowerCase()))]
}

/** 返回初始请求草稿。 */
export function emptyRequest(): RequestSpec {
  return {
    method: 'GET',
    url: '',
    query: [],
    headers: withDefaultRequestHeaders([]),
    headersConfigured: true,
    body: null,
    jsonBody: false,
    skipTlsVerification: false,
    timeoutMs: 10000,
  }
}

/** 执行变量只接受 JSON 对象。 */
export function parseVariables(value: string): Record<string, unknown> {
  const parsed: unknown = JSON.parse(value || '{}')
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw new Error('invalidVariables')
  }
  return parsed as Record<string, unknown>
}

/** 仅适用于当前套件实例的单次请求。 */
export interface HistorySettings {
  enabled: boolean
  maxBodyKib: number
  maxRecords: number
  retentionDays: number
}

/** 详情才包含受保留策略约束的响应，摘要列表不会预取正文。 */
export interface RequestDetail extends RequestRecord {
  mediaType: string | null
  responseBytes: number | null
  fileName: string | null
  previewTruncated: boolean
  bodyState: 'stored' | 'empty' | 'failed' | 'file' | 'binary' | 'disabled' | 'expired' | 'legacy'
  payload: Pick<Preview, 'body' | 'headers' | 'truncated'> | null
}
