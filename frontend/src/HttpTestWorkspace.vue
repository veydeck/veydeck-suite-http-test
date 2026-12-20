<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import {
  VeyActionMenu,
  VeyAlert,
  VeyButton,
  VeyCheckbox,
  VeyDescriptions,
  VeyEmpty,
  VeyIcon,
  VeyInput,
  VeySelect,
  VeySplitButton,
  VeyTabs,
  VeyTag,
  VeyTooltip,
} from '@veydeck/vue'
import {
  api,
  apiUrl,
  DEFAULT_ENVIRONMENT_ID,
  emptyRequest,
  parseVariables,
  queryFields,
  splitRequestAddress,
  withDefaultRequestHeaders,
} from './api'
import type {
  Field,
  HistoryEntry,
  HistoryPage,
  MissingVariable,
  RunPreview,
  Preview,
  RequestRecord,
  RequestSpec,
  Run,
  RunLimits,
  SavedEnvironment,
  SavedRequest,
  SavedScenario,
  ScenarioStepResult,
  Step,
} from './api'
import BodyPreview from './components/BodyPreview.vue'
import EnvironmentPanel from './components/EnvironmentPanel.vue'
import ExecutionSettings from './components/ExecutionSettings.vue'
import FieldEditor from './components/FieldEditor.vue'
import RunDetail from './components/RunDetail.vue'
import { english, t } from './suite'
import iconUrl from '../../assets/suite-icon.png'

const route = useRoute()
const router = useRouter()
const tab = computed(() =>
  route.name === 'response' ? 'requests' : String(route.name ?? 'requests'),
)
const requestPage = computed(() => (route.name === 'response' ? 'response' : 'requests'))
const tabs = computed(() => [
  { name: 'requests', label: t('请求', 'Requests') },
  { name: 'scenarios', label: t('场景', 'Scenarios') },
  { name: 'loadTest', label: t('压测', 'Load test') },
  { name: 'runs', label: t('记录', 'History') },
  { name: 'variables', label: t('全局变量', 'Global variables') },
  { name: 'settings', label: t('配置', 'Settings') },
])
const requestPages = computed(() => [
  { name: 'requests', label: t('请求', 'Request') },
  { name: 'response', label: t('响应', 'Response') },
])
const requestSections = computed(() => [
  { name: 'query', label: t('查询参数', 'Query parameters') },
  { name: 'headers', label: t('请求头', 'Headers') },
  { name: 'body', label: t('请求体', 'Body') },
])
const responseSections = computed(() => [
  { name: 'body', label: t('响应正文', 'Response body') },
  { name: 'headers', label: t('响应头', 'Response headers') },
])
const loadSources = computed(() => [
  { name: 'request', label: t('请求', 'Requests') },
  { name: 'scenario', label: t('场景', 'Scenarios') },
])
const historyFilters = computed(() => [
  { value: 'all', label: t('全部类型', 'All types') },
  { value: 'request', label: t('请求', 'Requests') },
  { value: 'run', label: t('压测', 'Load tests') },
])
const protocols = [
  { value: 'https', label: 'HTTPS' },
  { value: 'http', label: 'HTTP' },
]
const methods = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS'].map((method) => ({
  value: method,
  label: method,
}))
const requests = ref<SavedRequest[]>([])
const scenarios = ref<SavedScenario[]>([])
const historyEntries = ref<HistoryEntry[]>([])
const historyCursor = ref<string | null>(null)
const historyLoading = ref(false)
const historySidebar = ref<HTMLElement>()
const historyFilter = ref('all')
const historyId = ref('')
const deletedHistory = new Set<string>()
const hoveredHistoryUrl = ref('')
const historyMenu = ref<HTMLElement>()
const menuRecord = ref<HistoryEntry>()
let historyMenuTrigger: HTMLElement | undefined
const canDeleteMenuRecord = computed(
  () =>
    menuRecord.value &&
    !busy.value &&
    (menuRecord.value.kind === 'request' ||
      !['running', 'stopping'].includes(menuRecord.value.status)),
)
/** 记录标识包括类型，以处理历史数据中可能相同的 ID。 */
function historyKey(entry: HistoryEntry) {
  return `${entry.kind}:${entry.id}`
}
const selectedHistory = computed(
  () =>
    historyEntries.value.find((entry) => historyKey(entry) === historyId.value) ??
    historyEntries.value[0],
)
const requestId = ref('')
const scenarioId = ref('')
const requestName = ref('')
const scenarioName = ref('')
const scenarioSection = ref('steps')
const scenarioSections = computed(() => [
  { name: 'steps', label: t('请求步骤', 'Request steps') },
  { name: 'results', label: t('运行结果', 'Results') },
])
const scenarioResults = ref<ScenarioStepResult[]>([])
const resultTabs = computed(() => [
  { name: 'request', label: t('请求', 'Request') },
  { name: 'response', label: t('响应', 'Response') },
  { name: 'variables', label: t('变量', 'Variables') },
])
const detailTabs = ref<string[]>([])
const expandedSteps = ref(new Set<number>())

/** 从前序步骤查找最近一次赋值，标明变量来源。 */
function variableDetails(result: ScenarioStepResult, index: number) {
  const previous = scenarioResults.value.slice(0, index).reverse()
  return [
    ...result.references.map((name) => {
      const source = previous.findIndex((step) => Object.hasOwn(step.extracted, name))
      return {
        label: t('引用', 'Reference') + ' · ' + name,
        value:
          source < 0
            ? t('环境或运行变量', 'Environment or runtime variable')
            : '#' + (index - source) + ' → ' + previous[source]!.extracted[name],
      }
    }),
    ...result.rules.map((rule) => ({
      label: t('提取', 'Extract') + ' · ' + rule.name,
      value:
        rule.pointer +
        ' → ' +
        (Object.hasOwn(result.extracted, rule.name) ? result.extracted[rule.name] : '—'),
    })),
  ]
}

/** 获取当前选中的报文。 */
const resultRows = computed(() =>
  scenarioResults.value.map((result, index) => ({
    ...result,
    tabs:
      result.references.length || result.rules.length
        ? resultTabs.value
        : resultTabs.value.slice(0, 2),
    message: detailTabs.value[index] === 'request' ? result.request : result.response,
  })),
)

const scenarioRunning = ref(false)
const scenarioBusy = computed(() => busy.value || scenarioRunning.value)
const { url: initialUrl, ...initialRequest } = emptyRequest()
const initialAddress = splitRequestAddress(initialUrl)
const request = ref<
  Omit<RequestSpec, 'url' | 'timeoutMs'> & { host: string; path: string; timeoutMs: number | null }
>({
  ...initialRequest,
  host: initialAddress.host,
  path: initialAddress.path,
})
const rawQuery = ref<string>()
const canSend = computed(() => !!request.value.host.trim() && !busy.value)
/** 提示 JSON 请求体会使用的内容类型。 */
const automaticHeaders = computed(() => {
  const { jsonBody, body, headers } = request.value
  const hasContentType = headers.some((field) => field.name.toLowerCase() === 'content-type')
  return jsonBody && body && !hasContentType
    ? [{ label: 'Content-Type', value: 'application/json' }]
    : []
})
const protocol = ref<'http' | 'https'>('https')
const requestSection = ref('query')
const responseSection = ref('body')
const steps = ref<(Step & { editorKey: number })[]>([])
const scenarioStepsList = ref<HTMLElement>()
let nextStepKey = 0
const preview = ref<Preview>()
const responseError = ref('')
const currentRun = ref<Run>()
const error = ref('')
const busy = ref(false)
const variables = ref('')
const environments = ref<SavedEnvironment[]>([])
const activeEnvironmentKey = `veydeck.http-test.environment:${window.location.pathname}`
const activeEnvironmentId = ref(DEFAULT_ENVIRONMENT_ID)
const activeEnvironment = computed(() =>
  environments.value.find((environment) => environment.id === activeEnvironmentId.value),
)
const editingEnvironmentId = ref('')
const environmentName = ref('')
const environmentFields = ref<Field[]>([])
const environmentSection = ref('environment')
const localeTitle = computed(() => (english.value ? 'HTTP Testing' : 'HTTP 测试'))
const limits = ref<RunLimits>({ concurrency: 32, durationSecs: 300, rpsLimit: 100 })
const options = ref<Record<keyof RunLimits, number | null>>({
  concurrency: 5,
  durationSecs: 30,
  rpsLimit: 10,
})
const settingsSection = ref('request')
const runLimitKeys = ['concurrency', 'durationSecs', 'rpsLimit'] as const
const requestOptions = computed(() =>
  requests.value.map((saved) => ({
    value: saved.id,
    label: `${saved.request.method} · ${saved.name}`,
  })),
)
type RunSource = { type: 'request'; requestId: string } | { type: 'scenario'; scenarioId: string }
const loadKind = ref('request')
const loadRequestId = ref('')
const loadScenarioId = ref('')
const loadRequest = computed(() => requests.value.find((saved) => saved.id === loadRequestId.value))
const loadScenario = computed(() =>
  scenarios.value.find((saved) => saved.id === loadScenarioId.value),
)
const loadTarget = computed(() =>
  loadKind.value === 'request' ? loadRequest.value : loadScenario.value,
)
/** 按执行顺序解析场景步骤对应的已保存请求。 */
const loadSteps = computed(() => {
  const savedById = new Map(requests.value.map((saved) => [saved.id, saved]))
  return loadScenario.value?.steps.map((step) => savedById.get(step.requestId)) ?? []
})
const pendingRun = ref<{ source: RunSource; preview: RunPreview }>()
const scenarioReady = computed(
  () =>
    steps.value.length > 0 &&
    steps.value.every((step) => requests.value.some((saved) => saved.id === step.requestId)),
)
const environmentTitle = computed(() =>
  activeEnvironment.value ? environmentLabel(activeEnvironment.value) : t('默认环境', 'Default'),
)
const missingField = ref<MissingVariable['field']>()
watch(
  () => [request.value.host, request.value.path, activeEnvironmentId.value],
  () => {
    missingField.value = undefined
  },
)
let timer: ReturnType<typeof setInterval> | undefined
let runTrackingSequence = 0
let historySequence = 0
let disposed = false

/** 读取一页记录，丢弃来自旧筛选条件或已离开页面的结果。 */
async function loadHistoryPage(first = false) {
  const cursor = first ? null : historyCursor.value
  if (!first && (!cursor || historyLoading.value)) return
  const sequence = ++historySequence
  historyLoading.value = true
  const query = new URLSearchParams()
  if (historyFilter.value !== 'all') query.set('kind', historyFilter.value)
  if (cursor) query.set('before', cursor)
  try {
    const page = await api<HistoryPage>(`history?${query}`)
    if (disposed || sequence !== historySequence) return
    const entries = page.entries.filter((entry) => !deletedHistory.has(historyKey(entry)))
    historyEntries.value = first ? entries : [...historyEntries.value, ...entries]
    historyCursor.value = page.nextCursor
    if (first && !entries.some((entry) => historyKey(entry) === historyId.value)) {
      historyId.value = ''
    }
  } catch (cause) {
    if (!disposed && sequence === historySequence) report(cause)
  } finally {
    if (sequence === historySequence) historyLoading.value = false
  }
}

/** 切换模块或筛选条件时回到列表顶部。 */
function resetHistory() {
  historyEntries.value = []
  historyCursor.value = null
  deletedHistory.clear()
  if (historySidebar.value) historySidebar.value.scrollTop = 0
  void loadHistoryPage(true)
}

/** 接近侧栏底部时预取下一页。 */
function loadHistoryOnScroll(event: Event) {
  const sidebar = event.currentTarget as HTMLElement
  if (
    tab.value === 'runs' &&
    sidebar.scrollHeight - sidebar.scrollTop - sidebar.clientHeight < 96
  ) {
    void loadHistoryPage()
  }
}

/** 仅为侧栏中已经截断的地址展示完整文本。 */
function showHistoryUrl(event: PointerEvent, url?: string | null) {
  const row = event.currentTarget as HTMLElement
  const label = row.querySelector<HTMLElement>('[data-ui="history-url"]')
  hoveredHistoryUrl.value = url && label && label.scrollWidth > label.clientWidth ? url : ''
}

/** 在指针处打开菜单，键盘打开时对齐当前记录。 */
function openHistoryMenu(event: MouseEvent | KeyboardEvent, entry: HistoryEntry) {
  const menu = historyMenu.value
  if (!menu) return
  event.preventDefault()
  hoveredHistoryUrl.value = ''
  menuRecord.value = entry
  historyMenuTrigger = event.currentTarget as HTMLElement
  const row = historyMenuTrigger.getBoundingClientRect()
  const x = event instanceof MouseEvent ? event.clientX : row.left
  const y = event instanceof MouseEvent ? event.clientY : row.bottom
  if (!menu.matches(':popover-open')) menu.showPopover()
  menu.style.left = Math.max(0, Math.min(x, window.innerWidth - menu.offsetWidth)) + 'px'
  menu.style.top = Math.max(0, Math.min(y, window.innerHeight - menu.offsetHeight)) + 'px'
  void nextTick(() => {
    if (menu.matches(':popover-open')) {
      ;(menu.querySelector<HTMLButtonElement>('button:not(:disabled)') ?? menu).focus()
    }
  })
}

/** 点击菜单外部时关闭菜单。 */
function dismissHistoryMenu(event: PointerEvent) {
  const menu = historyMenu.value
  if (menu?.matches(':popover-open') && !event.composedPath().includes(menu)) menu.hidePopover()
}

/** 键盘关闭菜单后把焦点还给原记录。 */
function closeHistoryMenuFromKeyboard() {
  historyMenu.value?.hidePopover()
  historyMenuTrigger?.focus()
}

/** 删除菜单指向的记录，保留当前页与滚动位置。 */
function deleteHistoryRecord() {
  const entry = menuRecord.value
  if (!entry || !canDeleteMenuRecord.value) return
  historyMenu.value?.hidePopover()
  void perform(async () => {
    const collection = entry.kind === 'request' ? 'request-records' : 'runs'
    await api(`${collection}/${encodeURIComponent(entry.id)}`, 'DELETE')
    const key = historyKey(entry)
    deletedHistory.add(key)
    historyEntries.value = historyEntries.value.filter((record) => historyKey(record) !== key)
    if (historyId.value === key) historyId.value = ''
  })
}

/** 取消详情轮询和仍在等待返回的旧详情。 */
function stopRunTracking() {
  runTrackingSequence++
  if (timer) clearInterval(timer)
  timer = undefined
}

/** 将详情中的最新状态同步到侧栏摘要。 */
function updateRunDetails(run: Run) {
  currentRun.value = run
  const entry = historyEntries.value.find((item) => item.kind === 'run' && item.id === run.id)
  if (entry?.kind === 'run') entry.status = run.status
}

/** 保留稳定的运行轮询，直到任务写入终态。 */
async function followRun(id: string) {
  stopRunTracking()
  const sequence = runTrackingSequence
  const detailPath = `runs/${encodeURIComponent(id)}`
  const refresh = async () => {
    const latest = await api<Run>(detailPath)
    if (disposed || sequence !== runTrackingSequence) return
    updateRunDetails(latest)
    if (!['running', 'stopping'].includes(latest.status)) {
      stopRunTracking()
    }
  }
  if (currentRun.value?.id !== id) currentRun.value = undefined
  const first = await api<Run>(detailPath).catch((cause) => {
    if (!disposed && sequence === runTrackingSequence) throw cause
  })
  if (!first || disposed || sequence !== runTrackingSequence) return
  updateRunDetails(first)
  if (['running', 'stopping'].includes(first.status)) {
    let polling = false
    timer = setInterval(async () => {
      if (polling) return
      polling = true
      try {
        await refresh()
      } catch (cause) {
        if (sequence === runTrackingSequence) report(cause)
      } finally {
        polling = false
      }
    }, 1000)
  }
}

/** 诊断缺失变量时只显示字段和环境，不暴露其他变量的值。 */
function variableError(detail: MissingVariable, environment: string) {
  const field = {
    host: 'Host',
    path: 'Path',
    query: t('查询参数', 'Query'),
    headers: t('请求头', 'Headers'),
    body: t('请求体', 'Body'),
  }[detail.field]
  return t(
    `环境「${environment}」中缺少 ${field} 使用的变量「${detail.name}」。请检查全局变量或前序步骤。`,
    `Missing variable “${detail.name}” in ${field} (environment “${environment}”). Check global variables or previous steps.`,
  )
}
const verificationEnvironment = ref('')

/** 将服务错误码转换为可展示的文案。 */
function errorText(cause: unknown) {
  if (cause instanceof Error && cause.message === 'missingVariable' && cause.cause)
    return variableError(cause.cause as MissingVariable, environmentTitle.value)
  const reason = cause instanceof Error ? cause.message : String(cause)
  const failures: Record<string, [string, string]> = {
    invalidRequest: [
      '无法构造请求，请检查 URL、请求头、正文和变量。',
      'Check the URL, headers, body, and variables.',
    ],
    invalidTimeout: [
      '请在「配置 → 请求」中填写 100–60000 毫秒的整数超时。',
      'Enter an integer timeout from 100 to 60000 ms in Settings → Request.',
    ],
    invalidVariables: ['执行变量必须是 JSON 对象。', 'Execution variables must be a JSON object.'],
    invalidName: ['请输入 1–120 字的名称。', 'Enter a name between 1 and 120 characters.'],
    invalidExtraction: [
      '提取规则需要有效的变量名称和 JSON Pointer。',
      'Extraction requires a valid variable and JSON Pointer.',
    ],
    invalidSteps: ['场景需要 1–32 个步骤。', 'A scenario requires 1–32 steps.'],
    httpStatus: ['目标返回了非 2xx 状态码。', 'The target returned a non-2xx status.'],
    extractionFailed: [
      '无法从响应提取变量。请检查响应 JSON 和提取规则。',
      'Could not extract variables. Check the response JSON and extraction rules.',
    ],
    scenarioVerificationsBusy: [
      '当前验证任务较多，请稍后重试。',
      'Too many scenario verifications. Try again shortly.',
    ],
    targetChanged: [
      '压测目标已变化，请返回目标重新确认。',
      'Target changed. Go back and confirm again.',
    ],
    runActive: ['当前节点已有一场压测。', 'A load test is already running on this node.'],
    runRecordActive: [
      '请先停止压测，再删除记录。',
      'Stop the load test before deleting its record.',
    ],
    runLimits: ['压测参数超出节点限制。', 'Load options exceed this node’s limits.'],
    requestInUse: ['此请求正被场景引用。', 'This request is used by a scenario.'],
    credentialRequiresVariable: [
      '保存认证请求头时，请使用变量，例如 Bearer {{token}}。',
      'Use a variable in saved credentials, such as Bearer {{token}}.',
    ],
    missingVariable: ['缺少请求变量。', 'Missing request variable.'],
    dnsError: [
      'DNS 解析失败，请检查 Host 和节点 DNS 配置。',
      'DNS lookup failed. Check the host and node DNS.',
    ],
    connectionRefused: [
      '目标拒绝连接，请检查服务和端口。',
      'Connection refused. Check the service and port.',
    ],
    connectTimeout: [
      '建立连接超时，请检查网络和目标端口。',
      'Connection timed out. Check the network and target port.',
    ],
    tlsHandshakeError: [
      'TLS 握手失败，请检查目标端口是否支持 HTTPS。',
      'TLS handshake failed. Check whether the port supports HTTPS.',
    ],
    timeout: ['请求超时。', 'Request timed out.'],
    tlsCertificateError: [
      'TLS 证书校验失败。请检查证书是否受信任、有效且匹配目标地址。',
      'TLS certificate verification failed. Check that the certificate is trusted, valid, and matches the target.',
    ],
    transportError: ['连接目标失败。', 'Unable to connect to the target.'],
    downloadExpired: [
      '下载已超时或链接已失效，请检查请求超时设置后重新发送。',
      'The download timed out or the link expired. Check the request timeout and send again.',
    ],
    downloadInterrupted: [
      '文件传输中断，请检查网络和目标服务后重新发送。',
      'File transfer interrupted. Check the network and target service, then send again.',
    ],
    downloadsBusy: [
      '待下载的文件过多，请稍后重试。',
      'Too many files are waiting for download. Try again shortly.',
    ],
    invalidEnvironmentVariables: [
      '变量名称必须由 1–64 个字母、数字或下划线组成，且不能重复。',
      'Variable names must be unique and contain 1–64 letters, digits, or underscores.',
    ],
    environmentNotFound: [
      '找不到当前环境，请在「全局变量」重新选择。',
      'The active environment no longer exists. Select one in Global variables.',
    ],
    defaultEnvironmentRequired: [
      '默认环境不能删除。',
      'The default environment cannot be deleted.',
    ],
    shuttingDown: ['套件正在停机。', 'The suite is shutting down.'],
    notFound: ['未找到请求、场景或任务。', 'Request, scenario, or run not found.'],
  }
  const labels = failures[reason]
  return labels ? t(...labels) : reason
}

/** 保留当前操作的错误提示。 */
function report(cause: unknown) {
  error.value = errorText(cause)
}

/** 串行提交用户操作，同时报告服务错误。 */
async function perform(action: () => Promise<void>) {
  if (busy.value) return
  error.value = ''
  busy.value = true
  try {
    await action()
  } catch (cause) {
    report(cause)
  } finally {
    busy.value = false
  }
}

/** 将完整 URL 分散到地址栏和查询参数编辑器。 */
function applyRequestAddress(value: string) {
  const address = splitRequestAddress(value)
  if (address.protocol) protocol.value = address.protocol
  request.value.host = address.host
  request.value.path = address.path
  rawQuery.value = address.rawQuery
  request.value.query = queryFields(address.rawQuery)
}

/** 更新 Host，兼容将完整 URL 直接输入 Host 的操作。 */
function updateHost(value: string | number | null) {
  const host = String(value ?? '').trimStart()
  if (/^https?:\/\/[^\s]/i.test(host)) applyRequestAddress(host.trim())
  else request.value.host = host
}

/** 从 Host 或 Path 粘贴完整 URL 时更新整条请求地址。 */
function pasteRequestAddress(event: ClipboardEvent) {
  const value = event.clipboardData?.getData('text').trim()
  if (!value || !splitRequestAddress(value).protocol) return
  event.preventDefault()
  applyRequestAddress(value)
}

/** 选择已有请求或清空草稿，并回到编辑页。 */
function selectRequest(saved?: SavedRequest) {
  requestId.value = saved?.id ?? ''
  requestName.value = saved?.name ?? ''
  const { url, ...draft }: RequestSpec = saved
    ? { ...emptyRequest(), ...JSON.parse(JSON.stringify(saved.request)) }
    : emptyRequest()
  if (saved && !saved.request.headersConfigured) {
    draft.headers = withDefaultRequestHeaders(draft.headers)
  }
  const target = splitRequestAddress(url)
  protocol.value = target.protocol ?? 'https'
  rawQuery.value = target.rawQuery
  request.value = {
    ...draft,
    headersConfigured: true,
    host: target.host,
    path: target.path,
    query: [...queryFields(target.rawQuery), ...draft.query],
  }
  preview.value = undefined
  responseError.value = ''
  requestSection.value = 'query'
  responseSection.value = 'body'
  if (requestPage.value !== 'requests') void router.push({ name: 'requests' })
}

/** 选择已有场景或开始新场景。 */
function selectScenario(saved?: SavedScenario) {
  scenarioId.value = saved?.id ?? ''
  scenarioName.value = saved?.name ?? ''
  scenarioSection.value = 'steps'
  scenarioResults.value = []
  steps.value =
    saved?.steps.map(({ requestId, extract }) => ({
      editorKey: nextStepKey++,
      requestId,
      extract: extract.map((rule) => ({ ...rule })),
    })) ?? []
}

/** 拼接 HTTP(S) 地址并固定当前请求草稿。 */
function currentRequest(): RequestSpec {
  const { host, path, timeoutMs, ...draft } = request.value
  if (timeoutMs === null || !Number.isInteger(timeoutMs) || timeoutMs < 100 || timeoutMs > 60000) {
    throw new Error('invalidTimeout')
  }
  const hostname = host.trim()
  const pathname = path.trim() || '/'
  if (
    !hostname ||
    /[\s/\\?#@]/.test(hostname) ||
    !pathname.startsWith('/') ||
    /[?#]/.test(pathname)
  ) {
    throw new Error('invalidRequest')
  }
  const originalQuery = queryFields(rawQuery.value)
  const preserveRawQuery =
    rawQuery.value !== undefined &&
    originalQuery.every(
      (field, index) =>
        field.name === draft.query[index]?.name && field.value === draft.query[index]?.value,
    )
  return {
    ...draft,
    url:
      protocol.value + '://' + hostname + pathname + (preserveRawQuery ? '?' + rawQuery.value : ''),
    body: request.value.body || null,
    timeoutMs,
    query: draft.query
      .slice(preserveRawQuery ? originalQuery.length : 0)
      .filter((field) => field.name.trim())
      .map((field) => ({ ...field })),
    headers: request.value.headers
      .filter((field) => field.name.trim())
      .map((field) => ({ ...field })),
  }
}

/** 使用当前界面语言显示内置环境的名称。 */
function environmentLabel(environment: SavedEnvironment) {
  return environment.id === DEFAULT_ENVIRONMENT_ID ? t('默认环境', 'Default') : environment.name
}

/** 打开已有环境或初始化一个可编辑的空白环境。 */
function selectEnvironment(environment?: SavedEnvironment) {
  editingEnvironmentId.value = environment?.id ?? ''
  environmentName.value = environment ? environmentLabel(environment) : ''
  environmentFields.value = Object.entries(environment?.variables ?? {}).map(([name, value]) => ({
    name,
    value,
  }))
  environmentSection.value = 'environment'
}

/** 在当前套件地址下保留浏览器选中的环境。 */
function activateEnvironment(id: string) {
  activeEnvironmentId.value = id
  try {
    window.localStorage.setItem(activeEnvironmentKey, id)
  } catch {
    // 浏览器限制存储时，保留当前会话中的选择。
  }
}

/** 保存当前环境，保留同一变量的唯一值。 */
const saveEnvironment = () =>
  perform(async () => {
    const fields = environmentFields.value
      .map(({ name, value }) => ({ name: name.trim(), value }))
      .filter(({ name }) => name)
    if (
      fields.some(({ name }) => !/^[a-zA-Z0-9_]{1,64}$/.test(name)) ||
      new Set(fields.map(({ name }) => name)).size !== fields.length
    ) {
      throw new Error('invalidEnvironmentVariables')
    }
    const id = editingEnvironmentId.value
    const saved = await api<SavedEnvironment>(
      id ? 'environments/' + id : 'environments',
      id ? 'PUT' : 'POST',
      {
        name: environmentName.value.trim(),
        variables: Object.fromEntries(fields.map(({ name, value }) => [name, value])),
      },
    )
    const index = environments.value.findIndex((environment) => environment.id === saved.id)
    if (index < 0) environments.value.push(saved)
    else environments.value[index] = saved
    selectEnvironment(saved)
  })

/** 删除当前编辑的环境，并清理浏览器中的启用状态。 */
const deleteEnvironment = () =>
  perform(async () => {
    const id = editingEnvironmentId.value
    if (!id) return
    await api('environments/' + id, 'DELETE')
    environments.value = environments.value.filter((environment) => environment.id !== id)
    if (activeEnvironmentId.value === id) activateEnvironment(DEFAULT_ENVIRONMENT_ID)
    selectEnvironment()
  })

/** 将文本区输入转换为仅用于本次执行的变量。 */
function preparedVariables() {
  try {
    return parseVariables(variables.value)
  } catch {
    throw new Error('invalidVariables')
  }
}

/** 让浏览器从当前套件下载已经收到的响应。 */
function startBrowserDownload(id: string, name: string) {
  const link = document.createElement('a')
  link.href = apiUrl('downloads/' + encodeURIComponent(id)).href
  link.download = name
  document.body.append(link)
  link.click()
  link.remove()
}

const sendRequest = (download = false) =>
  perform(async () => {
    const draft = request.value
    let result: Preview | undefined
    let failure = ''
    const environment = environmentTitle.value
    let field: MissingVariable['field'] | undefined
    try {
      result = await api<Preview>('send', 'POST', {
        request: currentRequest(),
        environmentId: activeEnvironmentId.value,
        variables: preparedVariables(),
        download,
      })
    } catch (cause) {
      if (cause instanceof Error && cause.message === 'missingVariable' && cause.cause) {
        const detail = cause.cause as MissingVariable
        failure = variableError(detail, environment)
        field = detail.field
      } else failure = errorText(cause)
    } finally {
      if (tab.value === 'runs') resetHistory()
    }
    if (result?.downloadId && result.file) {
      // 原生下载保持流式传输，只在当前响应仍然可见时显示传输错误。
      const transfer = api<void>(`downloads/${encodeURIComponent(result.downloadId)}/result`)
      startBrowserDownload(result.downloadId, result.file.name)
      void transfer.catch((cause) => {
        if (preview.value?.downloadId === result.downloadId) responseError.value = errorText(cause)
      })
    }
    if (request.value !== draft) return
    preview.value = result
    missingField.value = field
    responseError.value = failure
    responseSection.value = 'body'
    if (tab.value === 'requests') await router.push({ name: 'response' })
  })

const sendActions = computed(() => [
  {
    label: t('发送并下载', 'Send and download'),
    handler: () => void sendRequest(true),
  },
])

const saveRequest = () =>
  perform(async () => {
    const id = requestId.value
    const saved = await api<SavedRequest>(id ? `requests/${id}` : 'requests', id ? 'PUT' : 'POST', {
      name: requestName.value,
      request: currentRequest(),
    })
    requestId.value = saved.id
    requests.value = await api<SavedRequest[]>('requests')
  })

const deleteRequest = () =>
  perform(async () => {
    await api(`requests/${requestId.value}`, 'DELETE')
    requests.value = await api<SavedRequest[]>('requests')
    selectRequest()
  })

/** 保存场景草稿并刷新可用于压测的场景。 */
const saveScenario = () =>
  perform(async () => {
    if (!scenarioReady.value) return
    const id = scenarioId.value
    const saved = await api<SavedScenario>(
      id ? `scenarios/${id}` : 'scenarios',
      id ? 'PUT' : 'POST',
      {
        name: scenarioName.value,
        steps: steps.value.map(({ requestId, extract }) => ({ requestId, extract })),
      },
    )
    scenarioId.value = saved.id
    scenarios.value = await api<SavedScenario[]>('scenarios')
  })
/** 运行一次当前场景草稿，并在原场景中显示逐步结果。 */
async function verifyScenario() {
  if (scenarioBusy.value || !scenarioReady.value) return
  scenarioRunning.value = true
  error.value = ''
  const environment = environmentTitle.value
  const draft = steps.value
  try {
    const { id } = await api<{ id: string }>('scenarios/verify', 'POST', {
      steps: draft.map(({ requestId, extract }) => ({ requestId, extract })),
      environmentId: activeEnvironmentId.value,
      variables: preparedVariables(),
    })
    while (!disposed && steps.value === draft) {
      const { results } = await api<{ results: ScenarioStepResult[] | null }>(
        `scenario-verifications/${encodeURIComponent(id)}`,
      )
      if (disposed || steps.value !== draft) return
      if (results) {
        verificationEnvironment.value = environment
        expandedSteps.value.clear()
        detailTabs.value = results.map((result) => (result.response ? 'response' : 'request'))
        scenarioResults.value = results
        scenarioSection.value = 'results'
        return
      }
      await new Promise((resolve) => setTimeout(resolve, 400))
    }
  } catch (cause) {
    if (!disposed && steps.value === draft && tab.value === 'scenarios') report(cause)
  } finally {
    scenarioRunning.value = false
  }
}

const deleteScenario = () =>
  perform(async () => {
    await api(`scenarios/${scenarioId.value}`, 'DELETE')
    scenarios.value = await api<SavedScenario[]>('scenarios')
    selectScenario()
  })

/** 添加一个请求步骤，并在更新后将其滚动到可见区域。 */
async function addScenarioStep() {
  if (!requests.value.length || steps.value.length >= 32) return
  steps.value.push({ editorKey: nextStepKey++, requestId: '', extract: [] })
  await nextTick()
  scenarioStepsList.value?.lastElementChild?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
}

/** 调整步骤顺序。 */
function moveScenarioStep(index: number, delta: number) {
  const destination = index + delta
  if (destination < 0 || destination >= steps.value.length) return
  const [step] = steps.value.splice(index, 1)
  if (step) steps.value.splice(destination, 0, step)
}

/** 为步骤菜单生成排序和删除操作。 */
function scenarioStepActions(index: number) {
  return [
    {
      label: t('上移', 'Move up'),
      icon: 'chevron-up',
      disabled: index === 0,
      handler: () => moveScenarioStep(index, -1),
    },
    {
      label: t('下移', 'Move down'),
      icon: 'chevron-down',
      disabled: index === steps.value.length - 1,
      handler: () => moveScenarioStep(index, 1),
    },
    {
      label: t('删除步骤', 'Delete step'),
      icon: 'trash',
      className: 'app-btn-delete',
      handler: () => steps.value.splice(index, 1),
    },
  ]
}

/** 使用已选的保存对象进入压测确认。 */
function openRun() {
  const target: RunSource | undefined =
    loadKind.value === 'request'
      ? loadRequest.value && { type: 'request', requestId: loadRequest.value.id }
      : loadScenario.value && { type: 'scenario', scenarioId: loadScenario.value.id }
  if (!target) return
  void perform(async () => {
    const preview = await api<RunPreview>('runs/preview', 'POST', {
      source: target,
      environmentId: activeEnvironmentId.value,
      variables: preparedVariables(),
    })
    if (tab.value !== 'loadTest' || disposed) return
    pendingRun.value = { source: target, preview }
    settingsSection.value = 'loadTest'
    await router.push({ name: 'settings' })
  })
}

/** 取消启动并回到压测目标。 */
function cancelRun() {
  pendingRun.value = undefined
  void router.push({ name: 'loadTest' })
}

const startRun = () =>
  perform(async () => {
    const target = pendingRun.value?.source
    if (!target) return
    for (const key of runLimitKeys) {
      const value = options.value[key]
      if (value === null || !Number.isInteger(value) || value < 1 || value > limits.value[key]) {
        throw new Error('runLimits')
      }
    }
    const result = await api<{ id: string }>('runs', 'POST', {
      preview: pendingRun.value?.preview,
      source: target,
      options: options.value,
      environmentId: activeEnvironmentId.value,
      variables: preparedVariables(),
    })
    pendingRun.value = undefined
    historyFilter.value = 'all'
    historyId.value = `run:${result.id}`
    await router.push({ name: 'runs' })
  })

const stopRun = () =>
  perform(async () => {
    const run = currentRun.value
    if (!run) return
    await api(`runs/${run.id}/stop`, 'POST')
    if (currentRun.value?.id === run.id) await followRun(run.id)
  })

const statusText = (status: string) =>
  ({
    running: t('运行中', 'Running'),
    completed: t('已完成', 'Completed'),
    stopping: t('正在停止', 'Stopping'),
    cancelled: t('已停止', 'Stopped'),
    failed: t('失败', 'Failed'),
    interrupted: t('已中断', 'Interrupted'),
  })[status] ?? status

/** 返回单次请求记录的紧凑结果标签。 */
function requestOutcome(record: RequestRecord) {
  if (record.status !== null) return `HTTP ${record.status}`
  return record.error === 'timeout' ? t('超时', 'Timeout') : t('失败', 'Failed')
}

/** 构建当前请求记录的详情字段。 */
const requestRecordDetails = computed(() => {
  const record = selectedHistory.value
  if (record?.kind !== 'request') return []
  return [
    { label: t('方法', 'Method'), value: record.method || '—' },
    { label: t('地址', 'Address'), value: record.url ?? '—' },
    { label: t('时间', 'Time'), value: new Date(record.launchedAtMs).toLocaleString() },
    { label: t('耗时', 'Duration'), value: `${record.elapsedMs.toFixed(1)} ms` },
    {
      label: t('结果', 'Result'),
      value: record.error ? errorText(record.error) : requestOutcome(record),
    },
  ]
})

const responseHeaderSpellings = new Map([
  ['content-md5', 'Content-MD5'],
  ['dnt', 'DNT'],
  ['etag', 'ETag'],
  ['te', 'TE'],
  ['www-authenticate', 'WWW-Authenticate'],
  ['x-dns-prefetch-control', 'X-DNS-Prefetch-Control'],
  ['x-xss-protection', 'X-XSS-Protection'],
])

/** 按惯用拼写显示响应头，包括常见缩写。 */
function displayResponseHeader(name: string) {
  const lower = name.toLowerCase()
  return (
    responseHeaderSpellings.get(lower) ??
    lower.replace(/(^|-)[a-z]/g, (prefix) => prefix.toUpperCase())
  )
}

/** 展示服务端提供的文件名称、类型和大小。 */
const responseFileDetails = computed(() => {
  const file = preview.value?.file
  if (!file) return []
  return [
    { label: 'Filename', value: file.name },
    { label: 'Content-Type', value: file.contentType ?? '—' },
    {
      label: 'Size',
      value: file.size === null ? t('未知', 'Unknown') : file.size.toLocaleString() + ' B',
    },
  ]
})

watch(tab, () => {
  error.value = ''
  historyMenu.value?.hidePopover()
  if (tab.value !== 'settings') pendingRun.value = undefined
})
watch(
  [tab, historyFilter],
  ([currentTab]) => {
    if (currentTab === 'runs') {
      resetHistory()
    } else {
      historySequence++
      historyLoading.value = false
    }
  },
  { immediate: true },
)
watch(
  () =>
    tab.value === 'runs' && selectedHistory.value?.kind === 'run' ? selectedHistory.value.id : '',
  (id) => {
    if (!id) {
      stopRunTracking()
      currentRun.value = undefined
    } else if (currentRun.value?.id !== id) {
      void followRun(id).catch(report)
    }
  },
)
onMounted(() =>
  perform(async () => {
    const [config, savedRequests, savedScenarios, savedEnvironments] = await Promise.all([
      api<{ limits: RunLimits }>('config'),
      api<SavedRequest[]>('requests'),
      api<SavedScenario[]>('scenarios'),
      api<SavedEnvironment[]>('environments'),
    ])
    limits.value = config.limits
    for (const key of runLimitKeys) {
      const value = options.value[key]
      if (value !== null) options.value[key] = Math.min(value, config.limits[key])
    }
    requests.value = savedRequests
    scenarios.value = savedScenarios
    environments.value = savedEnvironments
    try {
      const id = window.localStorage.getItem(activeEnvironmentKey)
      if (id && savedEnvironments.some((environment) => environment.id === id)) {
        activeEnvironmentId.value = id
      }
    } catch {
      // 浏览器限制存储时，环境仍可手动选择。
    }
    selectEnvironment(activeEnvironment.value)
  }),
)
onMounted(() => window.addEventListener('pointerdown', dismissHistoryMenu, true))
onBeforeUnmount(() => {
  disposed = true
  stopRunTracking()
  window.removeEventListener('pointerdown', dismissHistoryMenu, true)
})
</script>

<template>
  <main class="workspace" data-page="http-test">
    <header class="topbar">
      <div class="brand">
        <img :src="iconUrl" alt="" /><strong>{{ localeTitle }}</strong>
      </div>
      <nav :aria-label="t('工作区', 'Workspaces')">
        <VeyTabs
          :model-value="tab"
          :tabs="tabs"
          @update:model-value="router.push({ name: $event })"
        />
      </nav>
    </header>

    <div class="layout">
      <aside class="sidebar" data-slot="library">
        <div v-if="tab === 'runs'" class="history-filter">
          <VeySelect
            v-model="historyFilter"
            data-ui="history-type-filter"
            :options="historyFilters"
            :aria-label="t('记录类型', 'Record type')"
          />
        </div>
        <div ref="historySidebar" class="sidebar-content" @scroll.passive="loadHistoryOnScroll">
          <template v-if="tab === 'requests'">
            <div class="list-heading">
              <h2>{{ t('已保存请求', 'Saved requests') }}</h2>
              <VeyButton
                size="small"
                class="icon-button"
                :aria-label="t('新请求', 'New request')"
                @click="selectRequest()"
              >
                <VeyIcon name="plus" :size="14" />
              </VeyButton>
            </div>
            <VeyButton
              v-for="saved in requests"
              :key="saved.id"
              class="list-item"
              :aria-pressed="requestId === saved.id"
              @click="selectRequest(saved)"
            >
              <span class="method-text">{{ saved.request.method }}</span><span>{{
                saved.name
              }}</span>
            </VeyButton>
          </template>
          <template v-else-if="tab === 'scenarios'">
            <div class="list-heading">
              <h2>{{ t('已保存场景', 'Saved scenarios') }}</h2>
              <VeyButton
                size="small"
                class="icon-button"
                :aria-label="t('新场景', 'New scenario')"
                @click="selectScenario()"
              >
                <VeyIcon name="plus" :size="14" />
              </VeyButton>
            </div>
            <VeyButton
              v-for="saved in scenarios"
              :key="saved.id"
              class="list-item"
              :aria-pressed="scenarioId === saved.id"
              @click="selectScenario(saved)"
              >{{ saved.name }}</VeyButton
            >
          </template>
          <template v-else-if="tab === 'loadTest'">
            <div class="load-library" data-ui="load-source-picker">
              <VeyTabs v-model="loadKind" variant="inline" :tabs="loadSources" />
              <template v-if="loadKind === 'request'">
                <VeyButton
                  v-for="saved in requests"
                  :key="saved.id"
                  class="list-item"
                  :aria-pressed="loadRequestId === saved.id"
                  @click="loadRequestId = saved.id"
                >
                  <span class="method-text">{{ saved.request.method }}</span>
                  <span>{{ saved.name }}</span>
                </VeyButton>
                <p v-if="!requests.length" class="muted-copy">
                  {{ t('在请求模块保存请求后即可选择。', 'Save a request to select it here.') }}
                </p>
              </template>
              <template v-else>
                <VeyButton
                  v-for="saved in scenarios"
                  :key="saved.id"
                  class="list-item"
                  :aria-pressed="loadScenarioId === saved.id"
                  @click="loadScenarioId = saved.id"
                >
                  {{ saved.name }}
                </VeyButton>
                <p v-if="!scenarios.length" class="muted-copy">
                  {{ t('在场景模块保存场景后即可选择。', 'Save a scenario to select it here.') }}
                </p>
              </template>
            </div>
          </template>
          <template v-else-if="tab === 'variables'">
            <div class="list-heading">
              <h2>{{ t('环境', 'Environments') }}</h2>
              <VeyButton
                size="small"
                class="icon-button"
                :aria-label="t('新环境', 'New environment')"
                @click="selectEnvironment()"
              >
                <VeyIcon name="plus" :size="14" />
              </VeyButton>
            </div>
            <VeyButton
              v-for="environment in environments"
              :key="environment.id"
              class="list-item"
              :aria-pressed="editingEnvironmentId === environment.id"
              @click="selectEnvironment(environment)"
            >
              {{ environmentLabel(environment) }}
            </VeyButton>
          </template>
          <template v-else-if="tab === 'settings'">
            <div class="list-heading">
              <h2>{{ t('配置', 'Settings') }}</h2>
            </div>
            <VeyButton
              class="list-item"
              :disabled="!!pendingRun"
              :aria-pressed="settingsSection === 'request'"
              @click="settingsSection = 'request'"
              >{{ t('请求', 'Request') }}</VeyButton
            >
            <VeyButton
              class="list-item"
              :aria-pressed="settingsSection === 'loadTest'"
              @click="settingsSection = 'loadTest'"
              >{{ t('压测', 'Load test') }}</VeyButton
            >
          </template>
          <template v-else>
            <VeyTooltip
              v-for="entry in historyEntries"
              :key="historyKey(entry)"
              class="history-url-tooltip"
              :text="
                entry.kind === 'request' && entry.url === hoveredHistoryUrl ? hoveredHistoryUrl : ''
              "
              position="right"
              @pointerenter="
                showHistoryUrl($event, entry.kind === 'request' ? entry.url : undefined)
              "
              @pointerleave="hoveredHistoryUrl = ''"
            >
              <VeyButton
                class="list-item history-item"
                data-ui="history-row"
                :data-kind="entry.kind"
                :aria-pressed="selectedHistory && historyKey(selectedHistory) === historyKey(entry)"
                aria-haspopup="menu"
                @click="historyId = historyKey(entry)"
                @contextmenu="openHistoryMenu($event, entry)"
                @keydown.context-menu="openHistoryMenu($event, entry)"
                @keydown.shift.f10="openHistoryMenu($event, entry)"
              >
                <template v-if="entry.kind === 'request'">
                  <span class="history-request-line">
                    <span v-if="entry.method" class="method-text">{{ entry.method }}</span>
                    <span class="history-url" data-ui="history-url">
                      {{ entry.url ?? t('单次请求', 'Single request') }}
                    </span>
                  </span>
                  <small
                    >{{ requestOutcome(entry) }} ·
                    {{ new Date(entry.launchedAtMs).toLocaleString() }}</small
                  >
                </template>
                <template v-else>
                  <span>{{ entry.name }}</span>
                  <small>
                    {{ t('压测', 'Load test') }} · {{ statusText(entry.status) }} ·
                    {{ new Date(entry.launchedAtMs).toLocaleString() }}
                  </small>
                </template>
              </VeyButton>
            </VeyTooltip>
            <VeyButton
              v-if="historyCursor"
              class="list-item"
              data-ui="history-load-more"
              :disabled="historyLoading"
              @click="loadHistoryPage()"
            >
              {{ historyLoading ? t('加载中…', 'Loading…') : t('加载更多', 'Load more') }}
            </VeyButton>
          </template>
        </div>
        <footer class="sidebar-footer" data-ui="sidebar-footer">
          <span>{{ t('环境', 'Environment') }}</span>
          <span :title="activeEnvironment ? environmentLabel(activeEnvironment) : undefined">{{
            activeEnvironment ? environmentLabel(activeEnvironment) : t('默认环境', 'Default')
          }}</span>
        </footer>
      </aside>

      <section
        class="workarea panel-workarea"
        :class="{
          'request-workarea': tab === 'requests',
          'scenario-workarea': tab === 'scenarios',
        }"
        data-slot="content"
      >
        <div v-if="error" class="work-error">
          <VeyAlert type="error" role="alert">{{ error }}</VeyAlert>
        </div>
        <template v-if="tab === 'requests'">
          <div class="work-header request-toolbar" data-ui="request-toolbar">
            <VeyInput
              v-model="requestName"
              class="title-input"
              :aria-label="t('请求名称', 'Request name')"
              :placeholder="t('未命名请求', 'Untitled request')"
            />
            <div class="actions">
              <VeyButton v-if="requestId" :disabled="busy" @click="deleteRequest">{{
                t('删除', 'Delete')
              }}</VeyButton>
              <VeyButton :disabled="busy" @click="saveRequest">{{ t('保存', 'Save') }}</VeyButton>
              <VeySplitButton
                data-ui="request-send-actions"
                :label="t('发送', 'Send')"
                :menu-label="t('发送选项', 'Send options')"
                :disabled="!canSend"
                :actions="sendActions"
                @click="sendRequest()"
              />
            </div>
          </div>
          <form
            class="request-bar"
            data-ui="request-bar"
            @submit.prevent="canSend && sendRequest()"
          >
            <VeySelect
              v-model="request.method"
              :options="methods"
              :aria-label="t('方法', 'Method')"
            />
            <VeySelect
              :model-value="protocol"
              :options="protocols"
              :aria-label="t('协议', 'Protocol')"
              @update:model-value="protocol = $event === 'http' ? 'http' : 'https'"
            />
            <VeyInput
              :model-value="request.host"
              class="code-input"
              :invalid="missingField === 'host'"
              aria-label="Host"
              placeholder="api.example.com"
              @paste="pasteRequestAddress"
              @update:model-value="updateHost"
              @keydown.enter.prevent="canSend && sendRequest()"
            />
            <VeyInput
              v-model="request.path"
              class="code-input"
              :invalid="missingField === 'path'"
              aria-label="Path"
              placeholder="/"
              @paste="pasteRequestAddress"
              @keydown.enter.prevent="canSend && sendRequest()"
            />
          </form>

          <div class="panel workspace-panel request-panel" data-ui="request-panel">
            <nav data-ui="request-pages" :aria-label="t('请求与响应', 'Request and response')">
              <VeyTabs
                variant="panel"
                :model-value="requestPage"
                :tabs="requestPages"
                @update:model-value="router.push({ name: $event })"
              />
            </nav>
            <div
              v-if="requestPage === 'requests'"
              class="request-panel-body request-detail"
              data-ui="request-editor"
            >
              <VeyTabs
                v-model="requestSection"
                variant="inline"
                class="request-content-tabs"
                :tabs="requestSections"
              />
              <div v-if="requestSection !== 'body'" class="request-fields">
                <FieldEditor
                  v-if="requestSection === 'query'"
                  v-model="request.query"
                  :label="t('查询参数', 'Query parameters')"
                />
                <template v-else>
                  <FieldEditor v-model="request.headers" :label="t('请求头', 'Headers')" />
                  <section
                    v-if="automaticHeaders.length"
                    class="automatic-headers"
                    data-ui="automatic-headers"
                  >
                    <h3>{{ t('自动请求头', 'Automatic headers') }}</h3>
                    <VeyDescriptions :items="automaticHeaders" :column="1" />
                  </section>
                </template>
              </div>
              <div v-else class="body-editor">
                <VeyCheckbox v-model="request.jsonBody">JSON</VeyCheckbox>
                <VeyInput
                  v-model="request.body"
                  type="textarea"
                  class="code-input body-input"
                  :aria-label="t('请求正文', 'Request body')"
                />
              </div>
            </div>
            <div v-else class="request-panel-body response" data-ui="response">
              <template v-if="preview">
                <div class="inline response-summary">
                  <VeyTag
                    :type="
                      preview.status >= 400
                        ? 'danger'
                        : preview.status >= 300
                          ? 'warning'
                          : 'success'
                    "
                  >
                    {{ preview.status }}
                  </VeyTag>
                  <span>{{ preview.elapsedMs.toFixed(1) }} ms</span>
                </div>
                <VeyTabs
                  v-model="responseSection"
                  variant="inline"
                  class="request-content-tabs"
                  :tabs="responseSections"
                />
              </template>
              <div
                v-if="preview || responseError"
                class="response-content"
                data-ui="response-content"
                tabindex="0"
                role="region"
                :aria-label="t('响应内容', 'Response content')"
              >
                <VeyAlert v-if="responseError" type="error" data-ui="response-error" role="alert">
                  {{ responseError }}
                </VeyAlert>
                <template v-else-if="preview">
                  <VeyDescriptions
                    v-if="responseSection === 'headers'"
                    class="response-details"
                    data-ui="response-headers"
                    :items="
                      preview.headers.map((field) => ({
                        label: displayResponseHeader(field.name),
                        value: field.value,
                      }))
                    "
                    :column="1"
                  />
                  <VeyDescriptions
                    v-else-if="preview.file"
                    class="response-details"
                    data-ui="response-file"
                    :items="responseFileDetails"
                    :column="1"
                  />
                  <BodyPreview v-else-if="preview.body" :message="preview" />
                </template>
              </div>
              <VeyEmpty
                v-else
                class="response-empty"
                :description="t('发送后在这里查看响应', 'Send a request to see its response')"
              />
            </div>
          </div>
        </template>
        <template v-else-if="tab === 'scenarios'">
          <div class="work-header">
            <VeyInput
              v-model="scenarioName"
              class="title-input"
              :aria-label="t('场景名称', 'Scenario name')"
              :placeholder="t('未命名场景', 'Untitled scenario')"
            />
            <div class="actions">
              <VeyButton
                :disabled="scenarioBusy || !scenarioReady"
                data-ui="scenario-save"
                @click="saveScenario"
                >{{ t('保存', 'Save') }}</VeyButton
              >
              <VeyButton v-if="scenarioId" :disabled="busy" @click="deleteScenario">{{
                t('删除', 'Delete')
              }}</VeyButton>
              <VeyButton
                type="primary"
                :disabled="scenarioBusy || !scenarioReady"
                :aria-busy="scenarioRunning"
                data-ui="scenario-verify"
                @click="verifyScenario"
              >
                {{ t('运行一次', 'Run once') }}
              </VeyButton>
            </div>
          </div>
          <div class="panel workspace-panel scenario-editor" data-ui="scenario-editor">
            <div class="list-heading">
              <VeyTabs v-model="scenarioSection" :tabs="scenarioSections" variant="inline" />
              <VeyButton
                v-if="scenarioSection === 'steps'"
                :disabled="scenarioBusy || !requests.length || steps.length >= 32"
                @click="addScenarioStep"
              >
                {{ t('添加步骤', 'Add step') }}
              </VeyButton>
            </div>
            <template v-if="scenarioSection === 'steps'">
              <VeyEmpty
                v-if="!steps.length"
                class="panel-empty"
                data-ui="scenario-empty"
                :description="
                  requests.length
                    ? t(
                        '添加已保存的请求，开始编排场景。',
                        'Add a saved request to build the scenario.',
                      )
                    : t(
                        '先保存请求，再把它加入场景。',
                        'Save a request before adding it to a scenario.',
                      )
                "
              />
              <div v-else ref="scenarioStepsList" class="scenario-steps" data-ui="scenario-steps">
                <section
                  v-for="(step, index) in steps"
                  :key="step.editorKey"
                  class="step"
                  data-ui="scenario-step"
                  :aria-label="t(`步骤 ${index + 1}`, `Step ${index + 1}`)"
                >
                  <div class="step-toolbar" data-slot="toolbar">
                    <b>{{ index + 1 }}</b>
                    <VeySelect
                      v-model="step.requestId"
                      :options="requestOptions"
                      :placeholder="t('请选择请求', 'Select a request')"
                      :disabled="scenarioBusy"
                      :aria-label="t('步骤请求', 'Step request')"
                    />
                    <VeyButton
                      :disabled="scenarioBusy"
                      @click="step.extract.push({ name: '', pointer: '' })"
                    >
                      {{ t('提取 JSON 字段', 'Extract JSON field') }}
                    </VeyButton>
                    <VeyActionMenu
                      :label="t('操作', 'Actions')"
                      :disabled="scenarioBusy"
                      :actions="scenarioStepActions(index)"
                    />
                  </div>
                  <div v-if="step.extract.length" class="step-extractions" data-slot="extractions">
                    <div
                      v-for="(rule, ruleIndex) in step.extract"
                      :key="ruleIndex"
                      class="field-row"
                    >
                      <VeyInput
                        v-model="rule.name"
                        :disabled="scenarioBusy"
                        :aria-label="t('变量名', 'Variable name')"
                        :placeholder="t('变量名', 'Variable name')"
                      />
                      <VeyInput
                        v-model="rule.pointer"
                        :disabled="scenarioBusy"
                        aria-label="JSON Pointer"
                        placeholder="/data/id"
                      />
                      <VeyButton
                        size="small"
                        class="icon-button"
                        :aria-label="t('删除提取规则', 'Delete extraction')"
                        :disabled="scenarioBusy"
                        @click="step.extract.splice(ruleIndex, 1)"
                      >
                        <VeyIcon name="x" :size="14" />
                      </VeyButton>
                    </div>
                  </div>
                </section>
              </div>
            </template>
            <div
              v-else-if="scenarioResults.length"
              class="scenario-steps"
              data-ui="scenario-results"
            >
              <section
                v-for="(result, index) in resultRows"
                :key="index"
                class="step"
                data-ui="scenario-step-result"
              >
                <button
                  type="button"
                  class="step-summary"
                  data-ui="step-summary"
                  :aria-expanded="expandedSteps.has(index)"
                  @click="
                    expandedSteps.has(index)
                      ? expandedSteps.delete(index)
                      : expandedSteps.add(index)
                  "
                >
                  <VeyIcon name="chevron-down" :size="14" />
                  <b>{{ index + 1 }}</b>
                  <strong>{{ result.name }}</strong>
                  <VeyTag v-if="result.error" type="danger">{{ t('失败', 'Failed') }}</VeyTag>
                  <VeyTag v-else-if="result.elapsedMs === null">{{
                    t('未执行', 'Skipped')
                  }}</VeyTag>
                  <VeyTag v-else type="success">{{ t('成功', 'Passed') }}</VeyTag>
                  <span>{{ result.status }}</span>
                  <span>{{
                    result.elapsedMs === null ? '' : result.elapsedMs.toFixed(1) + ' ms'
                  }}</span>
                  <span class="step-url">{{ result.method }} {{ result.url }}</span>
                </button>
                <div
                  v-if="expandedSteps.has(index)"
                  class="step-result-detail"
                  data-ui="step-detail"
                >
                  <VeyAlert v-if="result.error" type="error">{{
                    result.missingVariable
                      ? variableError(result.missingVariable, verificationEnvironment)
                      : errorText(result.error)
                  }}</VeyAlert>
                  <VeyTabs
                    :model-value="detailTabs[index] ?? 'request'"
                    @update:model-value="detailTabs[index] = $event"
                    :tabs="result.tabs"
                    variant="inline"
                  />
                  <div class="step-report">
                    <VeyDescriptions
                      v-if="detailTabs[index] === 'variables'"
                      class="response-details"
                      data-ui="step-variables"
                      :items="variableDetails(result, index)"
                      :column="1"
                    />
                    <VeyDescriptions
                      v-else-if="result.message"
                      class="response-details"
                      data-ui="step-message"
                      :column="1"
                      :items="[
                        ...result.message.headers.map((field) => ({
                          label: displayResponseHeader(field.name),
                          value: field.value,
                        })),
                        ...(result.message.body || result.message.file
                          ? [{ label: 'Body', slot: 'body' }]
                          : []),
                      ]"
                    >
                      <template #body
                        ><BodyPreview v-if="result.message" :message="result.message"
                      /></template>
                    </VeyDescriptions>
                  </div>
                </div>
              </section>
            </div>
            <VeyEmpty
              v-else
              class="panel-empty"
              :description="
                t('运行一次场景后查看逐步结果', 'Run the scenario once to see step results')
              "
            />
          </div>
        </template>
        <template v-else-if="tab === 'loadTest'">
          <section
            class="panel workspace-panel"
            data-ui="load-workspace"
            aria-labelledby="load-title"
          >
            <header class="load-heading">
              <h1 id="load-title">{{ loadTarget?.name ?? t('压测目标', 'Load test target') }}</h1>
              <VeyButton v-if="loadTarget" type="primary" :disabled="busy" @click="openRun">
                {{ t('配置并开始', 'Configure and start') }}
              </VeyButton>
            </header>
            <template v-if="loadTarget">
              <h2>
                {{
                  loadKind === 'scenario'
                    ? t('场景步骤', 'Scenario steps')
                    : t('请求地址', 'Request URL')
                }}
              </h2>
              <div v-if="loadKind === 'request' && loadRequest" class="load-target">
                <VeyTag>{{ loadRequest.request.method }}</VeyTag>
                <code>{{ loadRequest.request.url }}</code>
              </div>
              <ol v-else class="load-steps" data-ui="load-scenario-steps">
                <li v-for="(saved, index) in loadSteps" :key="index">
                  <div v-if="saved" class="load-target">
                    <VeyTag>{{ saved.request.method }}</VeyTag>
                    <div>
                      <strong>{{ saved.name }}</strong>
                      <code>{{ saved.request.url }}</code>
                    </div>
                  </div>
                  <span v-else>{{ t('请求已删除', 'Request deleted') }}</span>
                </li>
              </ol>
            </template>
            <VeyEmpty
              v-else
              class="panel-empty"
              data-ui="load-empty"
              :description="
                t(
                  '从左侧选取一个已保存的请求或场景。',
                  'Select a saved request or scenario from the list.',
                )
              "
            />
          </section>
        </template>
        <EnvironmentPanel
          v-else-if="tab === 'variables'"
          v-model:section="environmentSection"
          v-model:name="environmentName"
          v-model:fields="environmentFields"
          v-model:temporary="variables"
          :saved="!!editingEnvironmentId"
          :active="!!editingEnvironmentId && editingEnvironmentId === activeEnvironmentId"
          :built-in="editingEnvironmentId === DEFAULT_ENVIRONMENT_ID"
          :busy="busy"
          @save="saveEnvironment"
          @delete="deleteEnvironment"
          @activate="activateEnvironment(editingEnvironmentId)"
        />
        <section
          v-else-if="tab === 'settings'"
          class="panel workspace-panel"
          data-ui="settings-page"
        >
          <h2>{{ pendingRun ? t('启动压测', 'Start load test') : t('配置', 'Settings') }}</h2>
          <section v-if="pendingRun" class="run-preview" data-ui="run-preview">
            <div class="run-title">
              <VeyTag>{{
                pendingRun.source.type === 'scenario' ? t('场景', 'Scenario') : t('请求', 'Request')
              }}</VeyTag>
              <strong>{{ pendingRun.preview.name }}</strong>
              <span>{{ t('环境', 'Environment') }} · {{ environmentTitle }}</span>
            </div>
            <ol>
              <li v-for="(target, index) in pendingRun.preview.steps" :key="index">
                <span v-if="pendingRun.source.type === 'scenario'"
                  >{{ index + 1 }}. {{ target.name }}</span
                >
                <code>{{ target.method }} {{ target.url }}</code>
                <span v-if="target.runtime">{{ t('运行时解析', 'Resolved at runtime') }}</span>
              </li>
            </ol>
          </section>
          <ExecutionSettings
            :section="settingsSection"
            v-model:timeout-ms="request.timeoutMs"
            v-model:skip-tls-verification="request.skipTlsVerification"
            v-model:options="options"
            :launching="!!pendingRun"
            :limits="limits"
            :busy="busy"
            @close="cancelRun"
            @start="startRun"
          />
        </section>
        <template v-else>
          <div
            v-if="selectedHistory?.kind === 'request'"
            class="panel history-detail"
            data-ui="request-record-detail"
          >
            <h2>{{ t('请求记录', 'Request record') }}</h2>
            <VeyDescriptions :items="requestRecordDetails" :column="1" />
          </div>
          <div
            v-else-if="currentRun && currentRun.id === selectedHistory?.id"
            class="panel workspace-panel run-panel"
            data-ui="run-detail"
          >
            <div class="load-heading">
              <div class="run-title">
                <h1>{{ currentRun.name }}</h1>
                <VeyTag>{{ statusText(currentRun.status) }}</VeyTag>
              </div>
              <VeyButton
                v-if="['running', 'stopping'].includes(currentRun.status)"
                :disabled="busy || currentRun.status === 'stopping'"
                data-ui="stop-run"
                @click="stopRun"
                >{{ t('停止压测', 'Stop run') }}</VeyButton
              >
            </div>
            <RunDetail :run="currentRun" :error-text="errorText" />
          </div>
          <VeyEmpty
            v-else
            :description="
              selectedHistory || historyLoading
                ? t('正在读取记录', 'Loading records')
                : t('暂无记录', 'No records')
            "
          />
        </template>
      </section>
    </div>
    <div
      ref="historyMenu"
      class="history-context-menu"
      data-ui="history-context-menu"
      :aria-label="t('记录操作', 'Record actions')"
      popover="manual"
      role="menu"
      tabindex="-1"
      @keydown.esc.stop.prevent="closeHistoryMenuFromKeyboard"
    >
      <VeyButton role="menuitem" :disabled="!canDeleteMenuRecord" @click="deleteHistoryRecord">
        {{ t('删除记录', 'Delete record') }}
      </VeyButton>
    </div>
  </main>
</template>
